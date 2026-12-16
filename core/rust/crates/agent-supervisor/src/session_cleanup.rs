//! Retire only proved-ended desktop state, under the same lock as launch.
use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use tokio::process::Command;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

const INTERVAL: Duration = Duration::from_secs(10 * 60);
const END_GRACE: Duration = Duration::from_secs(5 * 60);
const PER_SWEEP: usize = 6;
const MAX_RECORD: u64 = 4096;

fn uid() -> u32 {
    unsafe { libc::geteuid() }
}

fn protected_file(metadata: &Metadata) -> bool {
    metadata.is_file() && metadata.uid() == uid() && metadata.mode() & 0o022 == 0
}

fn private_directory(metadata: &Metadata) -> bool {
    metadata.is_dir() && metadata.uid() == uid() && metadata.mode() & 0o077 == 0
}

fn lock_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !protected_file(&file.metadata()?) {
        return Err(io::Error::other(
            "Session cleanup lock is not owned and protected",
        ));
    }
    Ok(file)
}

pub fn launch_lock(directory: &Path, session: Uuid) -> io::Result<File> {
    lock_file(&directory.with_file_name(format!(".{session}.launch-lock")))
}

fn try_lock(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn record(path: &Path) -> io::Result<Option<(String, Metadata)>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !protected_file(&metadata) || metadata.len() > MAX_RECORD {
        return Err(io::Error::other(
            "Session record is not owned and protected",
        ));
    }
    let mut value = String::new();
    file.take(MAX_RECORD + 1).read_to_string(&mut value)?;
    if value.len() as u64 > MAX_RECORD {
        return Err(io::Error::other("Session record exceeds its limit"));
    }
    Ok(Some((value, metadata)))
}

fn elapsed(metadata: &Metadata, age: Duration) -> bool {
    metadata
        .modified()
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|elapsed| elapsed >= age)
}

fn ended(directory: &Path, session: Uuid) -> io::Result<bool> {
    if let Some((value, metadata)) = record(&directory.join("ended"))? {
        return Ok(
            value.trim() == format!("AETHERDESK_SESSION_ENDED_V1 {session}")
                && elapsed(&metadata, END_GRACE),
        );
    }
    Ok(
        record(&directory.join("agent-exit"))?.is_some_and(|(value, metadata)| {
            crate::endpoint::reaped_pid(&value).is_some() && elapsed(&metadata, END_GRACE)
        }),
    )
}

fn endpoint_in_use(directory: &Path) -> io::Result<bool> {
    let Some((value, _)) = record(&directory.join("endpoint"))? else {
        return Ok(false);
    };
    let Some(endpoint) = crate::endpoint::parse(&value) else {
        return Ok(true);
    };
    // Read socket state without connecting to a functioning broker.
    let address = format!("0100007F:{:04X}", endpoint.port);
    Ok(fs::read_to_string("/proc/net/tcp")?
        .lines()
        .skip(1)
        .any(|line| {
            let mut fields = line.split_ascii_whitespace();
            fields.nth(1) == Some(address.as_str()) && fields.nth(1) != Some("06")
        }))
}

fn checked_proc<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(error.kind(), ErrorKind::NotFound)
                || error.raw_os_error() == Some(libc::ESRCH) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn proc_file(path: &Path) -> io::Result<Vec<u8>> {
    const LIMIT: u64 = 256 * 1024;
    let mut bytes = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::Error::other("Process inspection exceeds its limit"));
    }
    Ok(bytes)
}

fn process_in_use(proc: &Path, directory: &Path, session: Uuid) -> io::Result<bool> {
    let deadline = Instant::now() + Duration::from_millis(900);
    let id = session.to_string();
    let path = directory.as_os_str().as_bytes();
    // The launcher may have inherited a home path with a symbolic link.
    let session_component = format!("/.aetherdesk/sessions/{id}");
    let matches_path = |value: &[u8]| {
        [path, session_component.as_bytes()]
            .into_iter()
            .any(|path| value.windows(path.len()).any(|part| part == path))
    };
    for entry in fs::read_dir(proc)? {
        if Instant::now() >= deadline {
            return Err(io::Error::other("Session process inspection took too long"));
        }
        let entry = entry?;
        if !entry.file_name().as_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        if !checked_proc(entry.metadata())?.is_some_and(|metadata| metadata.uid() == uid()) {
            continue;
        }
        let process = entry.path();
        let Some(command) = checked_proc(proc_file(&process.join("cmdline")))? else {
            continue;
        };
        if matches_path(&command)
            || command
                .split(|byte| *byte == 0)
                .any(|arg| arg == id.as_bytes())
        {
            return Ok(true);
        }
        if checked_proc(proc_file(&process.join("environ")))?.is_some_and(|environment| {
            environment.split(|byte| *byte == 0).any(|variable| {
                [
                    b"XDG_RUNTIME_DIR=".as_slice(),
                    b"XAUTHORITY=",
                    b"DBUS_SESSION_BUS_ADDRESS=",
                    b"AETHERDESK_TEMP_DIR=",
                ]
                .iter()
                .any(|key| variable.strip_prefix(*key).is_some_and(matches_path))
            })
        }) {
            return Ok(true);
        }
        if checked_proc(fs::read_link(process.join("cwd")))?
            .is_some_and(|target| target.starts_with(directory))
        {
            return Ok(true);
        }
        if let Some(fds) = checked_proc(fs::read_dir(process.join("fd")))? {
            for fd in fds {
                if Instant::now() >= deadline {
                    return Err(io::Error::other(
                        "Session descriptor inspection took too long",
                    ));
                }
                if let Some(fd) = checked_proc(fd)? {
                    if checked_proc(fs::read_link(fd.path()))?
                        .is_some_and(|target| target.starts_with(directory))
                    {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

#[derive(Debug, Eq, PartialEq)]
struct Mount {
    id: u64,
    path: PathBuf,
    filesystem: String,
    owner: Option<u32>,
}

fn read_mounts(text: &str, session: &Path) -> io::Result<Vec<Mount>> {
    let invalid = || io::Error::other("Session mount table could not be verified");
    let mut entries = Vec::new();
    for line in text.lines() {
        let (fields, fs) = line.split_once(" - ").ok_or_else(invalid)?;
        let mut fields = fields.split_ascii_whitespace();
        let id = fields
            .next()
            .and_then(|id| id.parse().ok())
            .ok_or_else(invalid)?;
        let encoded = fields.nth(3).ok_or_else(invalid)?;
        let path = PathBuf::from(
            encoded
                .replace("\\040", " ")
                .replace("\\011", "\t")
                .replace("\\012", "\n")
                .replace("\\134", "\\"),
        );
        if path.starts_with(session) {
            let mut fields = fs.split_ascii_whitespace();
            let filesystem = fields.next().ok_or_else(invalid)?.to_owned();
            let owner = fields
                .nth(1)
                .ok_or_else(invalid)?
                .split(',')
                .find_map(|option| {
                    option
                        .strip_prefix("user_id=")
                        .and_then(|uid| uid.parse().ok())
                });
            entries.push(Mount {
                id,
                path,
                filesystem,
                owner,
            });
        }
    }
    Ok(entries)
}

async fn session_mounts(directory: &Path) -> io::Result<Vec<Mount>> {
    read_mounts(
        &tokio::fs::read_to_string("/proc/self/mountinfo").await?,
        directory,
    )
}

fn owned_runtime_mount(directory: &Path, mount: &Mount, owner: u32) -> bool {
    mount.owner == Some(owner)
        && ((mount.filesystem == "fuse.gvfsd-fuse" && mount.path == directory.join("runtime/gvfs"))
            || (mount.filesystem == "fuse.portal" && mount.path == directory.join("runtime/doc")))
}

async fn disconnected(path: &Path) -> io::Result<bool> {
    // A live FUSE daemon can block stat. Keep it out of the agent's blocking pool.
    let output = timeout(
        Duration::from_secs(1),
        Command::new("/usr/bin/stat")
            .args(["--format=%F", "--"])
            .arg(path)
            .env("LC_ALL", "C")
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    Ok(!output.status.success()
        && output
            .stderr
            .ends_with(b": Transport endpoint is not connected\n"))
}

async fn unmount(path: &Path) -> io::Result<()> {
    for helper in ["/usr/bin/fusermount3", "/usr/bin/fusermount"] {
        match timeout(
            Duration::from_secs(2),
            Command::new(helper)
                .args(["-u", "--"])
                .arg(path)
                .kill_on_drop(true)
                .output(),
        )
        .await
        {
            Ok(Ok(output)) if output.status.success() => return Ok(()),
            Ok(Err(error)) if error.kind() == ErrorKind::NotFound => continue,
            _ => break,
        }
    }
    Err(io::Error::other(
        "Normal unmount refused the disconnected session mount",
    ))
}

/// Also used by explicit End Session, before any recursive removal can cross a mount.
pub(crate) async fn release_session_mounts(directory: &Path) -> io::Result<()> {
    match tokio::fs::symlink_metadata(directory).await {
        Ok(metadata) if metadata.is_dir() && metadata.uid() == uid() => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        _ => return Err(io::Error::other("Session directory ownership changed")),
    }
    let directory = tokio::fs::canonicalize(directory).await?;
    let entries = session_mounts(&directory).await?;
    for mount in &entries {
        if !owned_runtime_mount(&directory, mount, uid())
            || entries
                .iter()
                .filter(|entry| entry.path == mount.path)
                .count()
                != 1
        {
            return Err(io::Error::other("Session contains an unexpected mount"));
        }
    }
    for mount in entries {
        if !disconnected(&mount.path).await? || !session_mounts(&directory).await?.contains(&mount)
        {
            return Err(io::Error::other(
                "Session mount state is still live or uncertain",
            ));
        }
        unmount(&mount.path).await?;
    }
    if !session_mounts(&directory).await?.is_empty() {
        return Err(io::Error::other("Session still contains a mount"));
    }
    Ok(())
}

fn generated_entry(relative: &str, kind: fs::FileType) -> bool {
    match relative {
        "runtime"
        | "runtime/gvfs"
        | "runtime/doc"
        | "runtime/dconf"
        | "runtime/pulse"
        | "runtime/dbus-1"
        | "runtime/dbus-1/services"
        | "drops" => return kind.is_dir(),
        "endpoint"
        | "health"
        | "ended"
        | "agent-exit"
        | "channel-groups"
        | "agent.log"
        | "agent.log.1"
        | "agent.log.2"
        | "runtime/dconf/user"
        | "runtime/pulse/pid"
        | "runtime/application-environment.sh"
        | "runtime/capture-viewers.lock" => return kind.is_file(),
        "runtime/pulse/native" => return kind.is_socket(),
        "runtime/application-launch.fifo" => return kind.is_fifo(),
        _ => {}
    }
    let Some(wayland) = relative.strip_prefix("runtime/wayland-") else {
        return false;
    };
    let digits = |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    if let Some(display) = wayland.strip_suffix(".lock") {
        kind.is_file() && digits(display)
    } else if let Some(authority) = wayland.strip_suffix(".Xauthority") {
        kind.is_file()
            && authority
                .split_once('-')
                .is_some_and(|(display, pid)| digits(display) && digits(pid))
    } else {
        kind.is_socket() && digits(wayland)
    }
}

fn generated_tree(directory: &Path, device: u64) -> io::Result<Option<Vec<(PathBuf, Metadata)>>> {
    let mut pending = vec![directory.to_path_buf()];
    let mut entries = Vec::new();
    while let Some(parent) = pending.pop() {
        for entry in fs::read_dir(parent)? {
            if entries.len() == 512 {
                return Ok(None);
            }
            let path = entry?.path();
            let relative = path
                .strip_prefix(directory)
                .ok()
                .and_then(Path::to_str)
                .unwrap_or("");
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.uid() != uid()
                || metadata.dev() != device
                || !generated_entry(relative, metadata.file_type())
            {
                return Ok(None);
            }
            if metadata.is_dir() {
                pending.push(path.clone());
            }
            entries.push((path, metadata));
        }
    }
    Ok(Some(entries))
}

fn remove_generated(entry: (PathBuf, Metadata)) -> io::Result<()> {
    let (path, expected) = entry;
    let metadata = fs::symlink_metadata(&path)?;
    if metadata.uid() != expected.uid()
        || metadata.dev() != expected.dev()
        || metadata.ino() != expected.ino()
        || metadata.file_type() != expected.file_type()
    {
        return Err(io::Error::other("Session artifact changed before removal"));
    }
    if expected.is_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

fn proof_file(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name == "ended" || name == "agent-exit")
}

fn remove_verified_tree(directory: &Path, entries: Vec<(PathBuf, Metadata)>) -> io::Result<()> {
    let mut proofs = Vec::new();
    // Remove children before their parent, and retire the end evidence last.
    // A concurrent addition makes remove_dir fail without sweeping that file.
    for entry in entries.into_iter().rev() {
        if proof_file(&entry.0) {
            proofs.push(entry);
        } else {
            remove_generated(entry)?;
        }
    }
    for entry in fs::read_dir(directory)? {
        if !proof_file(&entry?.path()) {
            return Err(io::Error::other(
                "Session contains new files; preserving it",
            ));
        }
    }
    for proof in proofs {
        remove_generated(proof)?;
    }
    fs::remove_dir(directory)
}

async fn clean_candidate(directory: &Path, session: Uuid, proc: &Path) -> io::Result<()> {
    let initial = fs::symlink_metadata(directory)?;
    if !private_directory(&initial) || !ended(directory, session)? {
        return Ok(());
    }
    let lock = launch_lock(directory, session)?;
    if !try_lock(&lock)? {
        return Ok(());
    }
    let unchanged = || {
        let current = fs::symlink_metadata(directory)?;
        Ok::<_, io::Error>(
            private_directory(&current)
                && current.dev() == initial.dev()
                && current.ino() == initial.ino()
                && ended(directory, session)?,
        )
    };
    if !unchanged()? || endpoint_in_use(directory)? {
        return Ok(());
    }
    let path = directory.to_owned();
    let proc = proc.to_owned();
    if tokio::task::spawn_blocking(move || process_in_use(&proc, &path, session))
        .await
        .map_err(io::Error::other)??
    {
        return Ok(());
    }
    release_session_mounts(directory).await?;
    if unchanged()? && session_mounts(directory).await?.is_empty() {
        if let Some(entries) = generated_tree(directory, initial.dev())? {
            remove_verified_tree(directory, entries)?;
            tracing::info!(%session, "cleaned up ended desktop artifacts");
        }
    }
    Ok(())
}

async fn sweep(sessions: &Path) -> io::Result<()> {
    crate::sessions_root::validate(sessions).await?;
    let parent = sessions
        .parent()
        .ok_or_else(|| io::Error::other("Missing AetherDesk directory"))?;
    let base = fs::symlink_metadata(parent)?;
    if !base.is_dir() || base.uid() != uid() || base.mode() & 0o022 != 0 {
        return Ok(());
    }
    let sessions = fs::canonicalize(sessions)?;
    let mut lock = lock_file(&sessions.join(".cleanup-lock"))?;
    if !try_lock(&lock)? {
        return Ok(());
    }
    let metadata = lock.metadata()?;
    if metadata.len() > 0 && !elapsed(&metadata, INTERVAL) {
        return Ok(());
    }
    let mut cursor = String::new();
    (&lock).take(64).read_to_string(&mut cursor)?;
    let mut candidates = Vec::new();
    for entry in fs::read_dir(&sessions)?.take(4096) {
        let entry = entry?;
        let name = entry.file_name();
        let Some(session) = name.to_str().and_then(|text| Uuid::parse_str(text).ok()) else {
            continue;
        };
        if name != session.to_string().as_str() || !entry.file_type()?.is_dir() {
            continue;
        }
        if ended(&entry.path(), session).unwrap_or(false) {
            candidates.push(session);
        }
    }
    candidates.sort_unstable();
    let offset = Uuid::parse_str(&cursor).ok().map_or(0, |previous| {
        candidates.partition_point(|session| *session <= previous)
    });
    let offset = if offset == candidates.len() {
        0
    } else {
        offset
    };
    candidates.rotate_left(offset);
    let mut last = Uuid::nil();
    for session in candidates.into_iter().take(PER_SWEEP) {
        if let Err(error) = clean_candidate(
            &sessions.join(session.to_string()),
            session,
            Path::new("/proc"),
        )
        .await
        {
            tracing::debug!(%session, %error, "deferred ended desktop cleanup");
        }
        last = session;
    }
    lock.rewind()?;
    lock.write_all(last.to_string().as_bytes())?;
    lock.set_len(36)?;
    Ok(())
}

pub async fn maintain(sessions: PathBuf) {
    // Wait until the new desktop has had time to start before inspecting old state.
    sleep(Duration::from_secs(30)).await;
    loop {
        if let Err(error) = sweep(&sessions).await {
            tracing::debug!(%error, "deferred host session cleanup");
        }
        sleep(INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn session(root: &Path) -> (PathBuf, Uuid) {
        let session = Uuid::new_v4();
        let directory = root.join(session.to_string());
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        (directory, session)
    }

    fn mark_ended(directory: &Path, session: Uuid) {
        let path = directory.join("ended");
        fs::write(&path, format!("AETHERDESK_SESSION_ENDED_V1 {session}\n")).unwrap();
        File::open(path)
            .unwrap()
            .set_modified(SystemTime::now() - END_GRACE - Duration::from_secs(60))
            .unwrap();
    }

    #[tokio::test]
    async fn sweep_keeps_detached_sessions_launching_sessions_and_user_files() {
        let home = tempfile::tempdir().unwrap();
        let proc = tempfile::tempdir().unwrap();
        let (stale, stale_id) = session(home.path());
        let (retained, retained_id) = session(home.path());
        let (launching, launching_id) = session(home.path());
        let (with_files, with_files_id) = session(home.path());
        let (with_helper, with_helper_id) = session(home.path());
        let (with_endpoint, with_endpoint_id) = session(home.path());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = crate::AgentServerEndpoint {
            port: listener.local_addr().unwrap().port(),
            token: [1; 32],
        };
        fs::write(
            with_endpoint.join("endpoint"),
            crate::endpoint::endpoint_text(&endpoint),
        )
        .unwrap();
        mark_ended(&with_endpoint, with_endpoint_id);
        fs::write(retained.join("agent.log"), "viewer disconnected").unwrap();
        mark_ended(&stale, stale_id);
        mark_ended(&launching, launching_id);
        mark_ended(&with_files, with_files_id);
        mark_ended(&with_helper, with_helper_id);
        fs::create_dir(with_files.join("drops")).unwrap();
        fs::write(with_files.join("drops/user.txt"), "keep this").unwrap();
        let lock = launch_lock(&launching, launching_id).unwrap();
        lock.try_lock().unwrap();
        let process = proc.path().join("123");
        fs::create_dir(&process).unwrap();
        fs::write(process.join("cmdline"), "xfce4-session\0").unwrap();
        fs::write(
            process.join("environ"),
            format!("XDG_RUNTIME_DIR={}/runtime\0", with_helper.display()),
        )
        .unwrap();

        let stale_log = stale.join("agent.log");
        fs::write(&stale_log, "stale log").unwrap();

        for (directory, id) in [
            (&stale, stale_id),
            (&retained, retained_id),
            (&launching, launching_id),
            (&with_files, with_files_id),
            (&with_helper, with_helper_id),
            (&with_endpoint, with_endpoint_id),
        ] {
            clean_candidate(directory, id, proc.path()).await.unwrap();
        }

        assert!(!stale.exists());
        assert!(retained.is_dir());
        assert!(launching.is_dir());
        assert!(with_helper.is_dir());
        assert!(with_endpoint.is_dir());
        assert_eq!(
            fs::read(with_files.join("drops/user.txt")).unwrap(),
            b"keep this"
        );
    }

    #[test]
    fn concurrent_user_file_is_preserved_with_the_session_end_record() {
        let home = tempfile::tempdir().unwrap();
        let (directory, session) = session(home.path());
        mark_ended(&directory, session);
        fs::write(directory.join("agent.log"), "stale log").unwrap();
        let device = fs::symlink_metadata(&directory).unwrap().dev();
        let recognized = generated_tree(&directory, device).unwrap().unwrap();
        fs::write(directory.join("user.txt"), "preserve this").unwrap();
        assert!(remove_verified_tree(&directory, recognized).is_err());
        assert_eq!(
            fs::read(directory.join("user.txt")).unwrap(),
            b"preserve this"
        );
        assert!(directory.join("ended").is_file());
    }

    #[test]
    fn ambiguous_recent_and_linked_end_records_do_not_authorize_cleanup() {
        let home = tempfile::tempdir().unwrap();
        let (directory, session) = session(home.path());
        let proof = directory.join("ended");
        fs::write(&proof, format!("AETHERDESK_SESSION_ENDED_V1 {session}\n")).unwrap();
        assert!(!ended(&directory, session).unwrap());
        mark_ended(&directory, Uuid::new_v4());
        assert!(!ended(&directory, session).unwrap());
        fs::remove_file(proof).unwrap();
        let external = home.path().join("outside");
        fs::write(&external, "user data").unwrap();
        symlink(&external, directory.join("agent-exit")).unwrap();
        assert!(ended(&directory, session).is_err());
    }

    #[test]
    fn runtime_mounts_require_an_exact_scoped_path_type_and_owner() {
        let directory = Path::new("/tmp/owned session");
        let text = concat!(
            "10 1 0:3 / /tmp/owned\\040session/runtime/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw,user_id=1000\n",
            "11 1 0:4 / /tmp/owned\\040session/runtime/doc rw - fuse.portal portal rw,user_id=1000\n",
            "12 1 0:5 / /tmp/owned\\040session/runtime/gvfs/nested rw - fuse.gvfsd-fuse gvfsd-fuse rw,user_id=1000\n",
            "13 1 0:6 / /tmp/other/runtime/doc rw - fuse.portal portal rw,user_id=1000\n",
            "14 1 0:7 / /tmp/owned\\040session/runtime/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw,user_id=1001\n",
        );
        let mounts = read_mounts(text, directory).unwrap();
        assert_eq!(mounts.len(), 4);
        assert!(owned_runtime_mount(directory, &mounts[0], 1000));
        assert!(owned_runtime_mount(directory, &mounts[1], 1000));
        assert!(!owned_runtime_mount(directory, &mounts[2], 1000));
        assert!(!owned_runtime_mount(directory, &mounts[3], 1000));
    }
}
