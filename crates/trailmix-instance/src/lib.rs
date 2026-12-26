//! One running Trailmix at a time, reachable from the command line.
//!
//! The running app listens on a loopback TCP port and writes `port token` to a file in the
//! user's config folder (readable only by the user on Unix). `tm <path>` reads that file,
//! connects, proves it knows the token and sends the path to show. Only loopback connections
//! are accepted, a wrong token is dropped, and the only thing a message can do is ask the app
//! to *show a folder*: it never runs anything.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE: &str = "instance";
const FOCUS_CMD: &str = "\x01focus";
/// Longest path (bytes) a message may carry.
const MAX_PATH: usize = 4096;

fn endpoint_file(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

fn token() -> io::Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Constant-time-ish equality (the token is random per run; this just avoids early exits).
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// A running listener. Dropping it removes the endpoint file.
pub struct Handle {
    file: PathBuf,
    port: u16,
    mine: String,
}

impl Handle {
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // Only remove our own record: a newer instance may have replaced it.
        if std::fs::read_to_string(&self.file).is_ok_and(|t| t == self.mine) {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

/// Starts listening; `on_path` is called (on the listener thread) with each valid request.
pub fn start(dir: &Path, on_path: impl Fn(PathBuf) + Send + 'static) -> io::Result<Handle> {
    std::fs::create_dir_all(dir)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let secret = token()?;
    let file = endpoint_file(dir);
    let mine = format!("{port} {secret}\n");
    write_private(&file, &mine)?;
    std::thread::Builder::new()
        .name("trailmix-instance".into())
        .spawn(move || {
            for conn in listener.incoming().flatten() {
                if !conn.peer_addr().is_ok_and(|a| a.ip().is_loopback()) {
                    continue;
                }
                let _ = handle(conn, &secret, &on_path);
            }
        })?;
    Ok(Handle { file, port, mine })
}

fn handle(conn: TcpStream, secret: &str, on_path: &dyn Fn(PathBuf)) -> io::Result<()> {
    conn.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut out = conn.try_clone()?;
    // Bounded reads: a hostile client cannot make us buffer without limit.
    let mut rd = BufReader::new(io::Read::take(&conn, (MAX_PATH + 128) as u64));
    let mut line = String::new();
    rd.read_line(&mut line)?;
    if !same(line.trim_end_matches(['\r', '\n']), secret) {
        return Ok(()); // wrong or missing token: say nothing
    }
    line.clear();
    rd.read_line(&mut line)?;
    let path = line.trim_end_matches(['\r', '\n']);
    if path == FOCUS_CMD {
        on_path(PathBuf::new());
        return out.write_all(b"ok\n");
    }
    if path.is_empty() || path.len() > MAX_PATH {
        return out.write_all(b"error\n");
    }
    on_path(PathBuf::from(path));
    out.write_all(b"ok\n")
}

#[cfg(unix)]
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(text.as_bytes())
}

#[cfg(not(unix))]
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    // The config folder is inside the user's profile, which other accounts cannot read.
    std::fs::write(path, text)
}

/// Asks a running instance to raise its window without opening a new tab.
pub fn focus(dir: &Path) -> io::Result<()> {
    send_raw(dir, FOCUS_CMD)
}

/// Asks a running instance to show `path`. `Err` means none is running (or it did not answer),
/// so the caller should start one.
pub fn send(dir: &Path, path: &Path) -> io::Result<()> {
    let p = path.to_string_lossy();
    if p.contains(['\n', '\r']) {
        return Err(io::Error::other("path contains a line break"));
    }
    send_raw(dir, &p)
}

fn send_raw(dir: &Path, payload: &str) -> io::Result<()> {
    let info = std::fs::read_to_string(endpoint_file(dir))?;
    let (port, secret) = info
        .trim()
        .split_once(' ')
        .ok_or_else(|| io::Error::other("bad endpoint file"))?;
    let port: u16 = port
        .parse()
        .map_err(|_| io::Error::other("bad endpoint file"))?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut conn = TcpStream::connect_timeout(&addr, Duration::from_millis(500))?;
    conn.set_read_timeout(Some(Duration::from_secs(2)))?;
    conn.write_all(format!("{secret}\n{payload}\n").as_bytes())?;
    let mut reply = String::new();
    BufReader::new(&conn).read_line(&mut reply)?;
    if reply.trim() == "ok" {
        Ok(())
    } else {
        Err(io::Error::other("the running instance refused the request"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trailmix-inst-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_running_instance_receives_the_path() {
        let d = scratch("ok");
        let (tx, rx) = channel();
        let h = start(&d, move |p| {
            let _ = tx.send(p);
        })
        .unwrap();
        send(&d, Path::new("/some/where")).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            Path::new("/some/where")
        );
        assert!(h.port() > 0);
    }

    #[test]
    fn with_no_instance_send_fails_so_the_caller_can_start_one() {
        let d = scratch("none");
        assert!(send(&d, Path::new("/x")).is_err());
        // A stale file from a crashed run: nothing listens on its port.
        std::fs::write(d.join(FILE), "9 deadbeef\n").unwrap();
        assert!(send(&d, Path::new("/x")).is_err());
    }

    #[test]
    fn a_wrong_token_is_ignored_and_dropping_the_handle_removes_the_file() {
        let d = scratch("tok");
        let (tx, rx) = channel();
        let h = start(&d, move |p| {
            let _ = tx.send(p);
        })
        .unwrap();
        let info = std::fs::read_to_string(d.join(FILE)).unwrap();
        let port: u16 = info.split(' ').next().unwrap().parse().unwrap();
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        c.write_all(b"not-the-token\n/etc\n").unwrap();
        let mut reply = String::new();
        let _ = BufReader::new(&c).read_line(&mut reply);
        assert!(reply.is_empty(), "no answer for a wrong token");
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        drop(h);
        assert!(!d.join(FILE).exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_endpoint_file_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("perm");
        let _h = start(&d, |_| {}).unwrap();
        let mode = std::fs::metadata(d.join(FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }

    #[test]
    fn focus_sends_an_empty_path_to_the_running_instance() {
        let d = scratch("focus");
        let (tx, rx) = channel();
        let _h = start(&d, move |p| {
            let _ = tx.send(p);
        })
        .unwrap();
        focus(&d).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            PathBuf::new()
        );
    }

    #[test]
    fn paths_with_line_breaks_are_refused_by_the_sender() {
        let d = scratch("nl");
        let _h = start(&d, |_| {}).unwrap();
        assert!(send(&d, Path::new("a\nb")).is_err());
    }
}
