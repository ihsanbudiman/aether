//! Download byte and publication checks against disposable loopback servers.
use model::Request;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};
use transport::{Cancel, Client, MAX_PREVIEW_BYTES, Response};

const WAIT: Duration = Duration::from_secs(10);

fn serve(reply: impl FnOnce(TcpStream) + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut reader = BufReader::new(&mut stream);
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        reply(stream)
    });
    format!("http://{addr}")
}

fn start(
    client: &Client,
    url: String,
    path: &Path,
) -> (Cancel, Receiver<Result<Response, String>>) {
    let (tx, rx) = mpsc::channel();
    let request = Request {
        method: "GET".into(),
        url,
        ..Request::default()
    };
    let cancel = client.download(request, Default::default(), 8, path.into(), move |res| {
        tx.send(res).unwrap()
    });
    (cancel, rx)
}

#[test]
fn full_file_with_short_binary_preview() {
    let client = Client::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("body");
    let size = MAX_PREVIEW_BYTES + 135_799;
    let url = serve(move |mut stream| {
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\n\r\n").unwrap();
        let chunk = [0x87; 65536];
        for _ in 0..size / chunk.len() {
            stream.write_all(&chunk).unwrap();
        }
        stream.write_all(&vec![0xff; size % chunk.len()]).unwrap();
    });
    let (_, done) = start(&client, url, &path);
    let res = done.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(res.status, 200);
    assert_eq!(res.bytes, size);
    assert!(res.truncated && res.binary);
    assert_eq!(res.body_bytes().len(), MAX_PREVIEW_BYTES);
    assert!(res.body_bytes().iter().all(|b| *b == 0x87));
    let meta = fs::metadata(&path).unwrap();
    assert_eq!(meta.len(), size as u64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(meta.permissions().mode() & 0o077, 0);
    }
    let bytes = fs::read(path).unwrap();
    assert!(bytes.ends_with(&[0xff; 12]));
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn incomplete_response_drops_private_partial() {
    let client = Client::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let url = serve(|mut stream| {
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\nshort")
            .unwrap()
    });
    let (_, done) = start(&client, url, &dir.path().join("body"));
    assert!(done.recv_timeout(WAIT).unwrap().is_err());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn cancellation_removes_staged_bytes() {
    let client = Client::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("body");
    let (sent, ready) = mpsc::channel();
    let url = serve(move |mut stream| {
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n")
            .unwrap();
        stream.write_all(&vec![1; 130000]).unwrap();
        sent.send(()).unwrap();
        let _ = stream.read(&mut [0]);
    });
    let (cancel, done) = start(&client, url, &path);
    ready.recv_timeout(WAIT).unwrap();
    assert!(!path.exists());
    cancel.cancel();
    assert_eq!(
        done.recv_timeout(WAIT).unwrap().err().unwrap(),
        "Request cancelled."
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn cancelling_a_live_download_keeps_only_complete_events_and_no_file() {
    let client = Client::new().unwrap().with_preview_limit(32);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream");
    let url = serve(move |mut stream| {
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n\
              event: update\r\ndata: hello\r\nextension: ignored\r\n\r\ndata: incomplete",
            )
            .unwrap();
        let _ = stream.read(&mut [0]);
    });
    let (tx, rows) = mpsc::channel();
    let (complete, done) = mpsc::channel();
    let cancel = client.send_with_events(
        Request {
            method: "GET".into(),
            url,
            ..Default::default()
        },
        Default::default(),
        5,
        Some(path.clone()),
        move |batch| {
            for row in batch {
                tx.send(row).unwrap();
            }
        },
        move |response| complete.send(response).unwrap(),
    );
    let row = rows.recv_timeout(WAIT).unwrap();
    assert_eq!(row.name, "update");
    assert_eq!(row.data, "hello");
    assert!(!path.exists());
    cancel.cancel();
    assert_eq!(
        done.recv_timeout(WAIT).unwrap().err().unwrap(),
        "Request cancelled."
    );
    assert!(rows.try_recv().is_err());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn refuses_existing_and_racing_destinations() {
    let client = Client::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("body");
    let race = path.clone();
    let url = serve(move |mut stream| {
        fs::write(race, b"original").unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew")
            .unwrap();
    });
    for target in [url, "http://127.0.0.1:1".into()] {
        let (_, done) = start(&client, target, &path);
        let err = done.recv_timeout(WAIT).unwrap().err().unwrap();
        assert!(err.contains("already exists"));
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
