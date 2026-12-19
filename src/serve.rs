//! Serves one generated page over HTTP on the local machine.
//!
//! A large workspace yields a page that some viewers refuse to open from
//! disk. Only the page itself is served: it embeds everything it shows.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread;

use camino::Utf8Path;

/// How many ports above the asked one to try when it is taken.
const PORT_ATTEMPTS: u16 = 20;

/// Binds `address`, or the next free port above it when it is taken, so a
/// second page can be served while the first is still open.
pub(super) fn bind(address: SocketAddr) -> io::Result<TcpListener> {
    let mut candidate = address;
    for _ in 0..PORT_ATTEMPTS {
        match TcpListener::bind(candidate) {
            Err(error) if error.kind() == io::ErrorKind::AddrInUse && candidate.port() != 0 => {
                candidate.set_port(candidate.port().checked_add(1).ok_or(error)?);
            }
            bound => return bound,
        }
    }
    TcpListener::bind(candidate)
}

/// Answers requests for `page` until the process is stopped.
pub(super) fn serve(listener: &TcpListener, page: &Utf8Path) -> io::Result<()> {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let page = page.to_owned();
        thread::spawn(move || {
            // A reader that goes away mid-response is not our failure.
            let _ = respond(stream, &page);
        });
    }
    Ok(())
}

/// What a request asks for, once its line is read.
enum Route {
    Page { body: bool },
    NotFound,
    NotAllowed,
}

fn respond(mut stream: TcpStream, page: &Utf8Path) -> io::Result<()> {
    let request = read_request_line(&stream)?;
    match route(&request, page.file_name().unwrap_or("")) {
        Route::Page { body } => send_page(&mut stream, page, body),
        Route::NotFound => reply(&mut stream, "404 Not Found", ""),
        Route::NotAllowed => reply(
            &mut stream,
            "405 Method Not Allowed",
            "Allow: GET, HEAD\r\n",
        ),
    }
}

/// Reads the request line, then drains the headers so the client sees a
/// complete exchange.
fn read_request_line(stream: &TcpStream) -> io::Result<String> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut header = String::new();
    while reader.read_line(&mut header)? > 2 {
        header.clear();
    }
    Ok(request)
}

/// `/` and `/<name>` are the page; any query or fragment is ignored.
fn route(request: &str, name: &str) -> Route {
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts
        .next()
        .unwrap_or("")
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    let body = match method {
        "GET" => true,
        "HEAD" => false,
        _ => return Route::NotAllowed,
    };
    if path == "/" || path.strip_prefix('/') == Some(name) {
        Route::Page { body }
    } else {
        Route::NotFound
    }
}

fn send_page(stream: &mut TcpStream, page: &Utf8Path, body: bool) -> io::Result<()> {
    let mut file = File::open(page)?;
    let length = file.metadata()?.len();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {length}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
    )?;
    if body {
        io::copy(&mut file, stream)?;
    }
    stream.flush()
}

fn reply(stream: &mut TcpStream, status: &str, headers: &str) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\n{headers}Content-Length: 0\r\nConnection: close\r\n\r\n"
    )?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;
    use std::io::Read;

    fn get(address: std::net::SocketAddr, request: &str) -> String {
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn serves_only_the_page() {
        let directory = std::env::temp_dir().join(format!("pion-serve-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let page = Utf8PathBuf::try_from(directory.join("space.html")).unwrap();
        std::fs::write(&page, "<p>map</p>").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || serve(&listener, &page));

        let root = get(address, "GET / HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(root.starts_with("HTTP/1.1 200 OK"), "{root}");
        assert!(root.ends_with("<p>map</p>"), "{root}");
        let named = get(address, "GET /space.html?x=1 HTTP/1.1\r\n\r\n");
        assert!(named.ends_with("<p>map</p>"), "{named}");
        let head = get(address, "HEAD / HTTP/1.1\r\n\r\n");
        assert!(
            head.contains("Content-Length: 10") && !head.contains("map"),
            "{head}"
        );
        let other = get(address, "GET /../Cargo.toml HTTP/1.1\r\n\r\n");
        assert!(other.starts_with("HTTP/1.1 404"), "{other}");
        let post = get(address, "POST / HTTP/1.1\r\n\r\n");
        assert!(post.starts_with("HTTP/1.1 405"), "{post}");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn moves_past_a_taken_port() {
        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = taken.local_addr().unwrap();
        let next = bind(address).unwrap().local_addr().unwrap();
        assert_ne!(next.port(), address.port());
        assert!(next.port() > address.port() && next.port() <= address.port() + PORT_ATTEMPTS);
    }
}
