use std::io::{Read, Write};
use std::time::Duration;

use mlua::{ExternalError, Function, Lua};
use yazi_tty::TTY;

use super::Utils;

/// Write a query to a writer, then read a response from a reader until the
/// terminator sequence appears or the timeout is reached.
///
/// This is the core I/O function, decoupled from the real TTY so it can be
/// tested with any `Read` + `Write` pair (in-memory buffers, TCP sockets,
/// etc.).
///
/// Returns the raw response bytes as a UTF-8 string (lossy-converted).
pub fn query_with_response<W, R>(
	writer: &mut W,
	reader: &mut R,
	query: &[u8],
	timeout: Duration,
	terminator: &[u8],
) -> std::io::Result<String>
where
	W: Write,
	R: Read,
{
	// Send the query
	writer.write_all(query)?;
	writer.flush()?;

	// Read response byte-by-byte until terminator or timeout
	let mut buf = Vec::with_capacity(256);
	let now = std::time::Instant::now();

	loop {
		if now.elapsed() > timeout {
			return Err(std::io::Error::new(
				std::io::ErrorKind::TimedOut,
				format!("Terminal query timed out after {}ms", timeout.as_millis()),
			));
		}

		let mut byte = [0u8; 1];
		match reader.read(&mut byte) {
			Ok(0) => {
				return Err(std::io::Error::new(
					std::io::ErrorKind::UnexpectedEof,
					"Terminal closed the connection",
				));
			}
			Ok(_) => {
				buf.push(byte[0]);
				if buf.len() >= terminator.len()
					&& &buf[buf.len() - terminator.len()..] == terminator
				{
					return Ok(String::from_utf8_lossy(&buf).into_owned());
				}
			}
			Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
				std::thread::sleep(Duration::from_millis(5));
				continue;
			}
			Err(e) => return Err(e),
		}
	}
}

/// The OSC 7771 protocol constants for MIME type queries.
///
/// **Protocol spec (for terminal emulator implementors):**
///
/// | Direction  | Format                          |
/// |------------|---------------------------------|
/// | Request    | `OSC 7771 ; <path> ST`         |
/// | Response   | `OSC 7771 ; <mime-type> ST`    |
///
/// Where:
/// - `OSC` = `\x1b]` (ESC ])
/// - `ST`  = `\x07` (BEL — used instead of `\x1b\\` for broader compat)
/// - `<path>` = absolute file path (UTF-8, no escaping needed)
/// - `<mime-type>` = standard MIME type string, e.g. `text/plain`, `image/png`
///
/// If the terminal does not recognize the path or cannot determine the type,
/// it should respond with `OSC 7771 ; application/octet-stream ST`.
/// If the terminal does not support this protocol at all, it will not respond,
/// and the caller should fall back to alternative MIME detection.
pub mod osc7771 {
	pub const OSC_PREFIX: &[u8] = b"\x1b]7771;";
	pub const TERMINATOR: &[u8] = b"\x07"; // BEL as ST

	/// Build a MIME query escape sequence for the given file path.
	pub fn build_query(path: &str) -> Vec<u8> {
		let mut seq = Vec::with_capacity(OSC_PREFIX.len() + path.len() + TERMINATOR.len());
		seq.extend_from_slice(OSC_PREFIX);
		seq.extend_from_slice(path.as_bytes());
		seq.extend_from_slice(TERMINATOR);
		seq
	}

	/// Build a MIME response escape sequence for the given MIME type.
	pub fn build_response(mime: &str) -> Vec<u8> {
		let mut seq = Vec::with_capacity(OSC_PREFIX.len() + mime.len() + TERMINATOR.len());
		seq.extend_from_slice(OSC_PREFIX);
		seq.extend_from_slice(mime.as_bytes());
		seq.extend_from_slice(TERMINATOR);
		seq
	}

	/// Parse the MIME type from a raw OSC 7771 response string.
	/// Returns `None` if the response doesn't match the expected format.
	pub fn parse_mime(response: &str) -> Option<&str> {
		// Look for the pattern: ESC ] 7771 ; <mime-type> BEL
		let prefix = "\x1b]7771;";
		let start = response.find(prefix)?;
		let after_prefix = &response[start + prefix.len()..];
		let end = after_prefix.find('\x07')?;
		let mime = &after_prefix[..end];
		if mime.is_empty() {
			None
		} else {
			Some(mime)
		}
	}
}

impl Utils {
	pub(super) fn query_terminal(lua: &Lua) -> mlua::Result<Function> {
		lua.create_async_function(
			|_, (seq, timeout_ms, terminator): (String, Option<u64>, Option<String>)| async move {
				let timeout = Duration::from_millis(timeout_ms.unwrap_or(1000));
				let term = terminator.unwrap_or_else(|| "\x1b\\".to_owned());

				// Write the escape sequence to TTY
				{
					let mut w = TTY.lockout();
					w.write_all(seq.as_bytes()).map_err(|e| {
						format!("Failed to write to TTY: {e}").into_lua_err()
					})?;
					w.flush().map_err(|e| {
						format!("Failed to flush TTY: {e}").into_lua_err()
					})?;
				}

				// Read response until terminator or timeout
				let term_bytes = term.as_bytes().to_vec();
				let (buf, result) = TTY.read_until(timeout, |_b, buf| {
					if buf.len() >= term_bytes.len() {
						buf[buf.len() - term_bytes.len()..] == term_bytes[..]
					} else {
						false
					}
				});

				match result {
					Ok(()) => Ok(String::from_utf8_lossy(&buf).into_owned()),
					Err(e) => {
						Err(format!("Terminal query timed out after {}ms: {e}", timeout.as_millis())
							.into_lua_err())
					}
				}
			},
		)
	}
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
	use super::*;
	use std::io::Cursor;
	use std::net::{TcpListener, TcpStream};

	// ------------------------------------------------------------------
	// Unit: Lua function creation
	// ------------------------------------------------------------------

	#[test]
	fn query_terminal_creates_valid_lua_function() {
		let lua = Lua::new();
		let result = Utils::query_terminal(&lua);
		assert!(
			result.is_ok(),
			"query_terminal should create a valid Lua async function"
		);
	}

	// ------------------------------------------------------------------
	// Unit: osc7771 protocol helpers
	// ------------------------------------------------------------------

	#[test]
	fn osc7771_build_query_format() {
		let query = osc7771::build_query("/tmp/test.txt");
		assert_eq!(&query, b"\x1b]7771;/tmp/test.txt\x07");
	}

	#[test]
	fn osc7771_build_response_format() {
		let resp = osc7771::build_response("text/plain");
		assert_eq!(&resp, b"\x1b]7771;text/plain\x07");
	}

	#[test]
	fn osc7771_parse_mime_valid_responses() {
		assert_eq!(osc7771::parse_mime("\x1b]7771;text/plain\x07"), Some("text/plain"));
		assert_eq!(osc7771::parse_mime("\x1b]7771;image/png\x07"), Some("image/png"));
		assert_eq!(
			osc7771::parse_mime("\x1b]7771;application/json\x07"),
			Some("application/json")
		);
		assert_eq!(
			osc7771::parse_mime("\x1b]7771;application/x-tar\x07"),
			Some("application/x-tar")
		);
		assert_eq!(
			osc7771::parse_mime("\x1b]7771;inode/directory\x07"),
			Some("inode/directory")
		);
		assert_eq!(
			osc7771::parse_mime("\x1b]7771;application/vnd.oasis.opendocument.text\x07"),
			Some("application/vnd.oasis.opendocument.text")
		);
	}

	#[test]
	fn osc7771_parse_mime_rejects_invalid() {
		// Wrong OSC number
		assert_eq!(osc7771::parse_mime("\x1b]9999;text/plain\x07"), None);
		// Empty response
		assert_eq!(osc7771::parse_mime(""), None);
		// Garbage
		assert_eq!(osc7771::parse_mime("garbage"), None);
		// Empty MIME type
		assert_eq!(osc7771::parse_mime("\x1b]7771;\x07"), None);
		// No terminator
		assert_eq!(osc7771::parse_mime("\x1b]7771;text/plain"), None);
	}

	// ------------------------------------------------------------------
	// Unit: terminator detection
	// ------------------------------------------------------------------

	#[test]
	fn terminator_detection_st() {
		let term = b"\x1b\\";
		let buf: Vec<u8> = b"response\x1b\\".to_vec();
		assert!(buf.ends_with(term));

		let buf: Vec<u8> = b"response".to_vec();
		assert!(!buf.ends_with(term));
	}

	#[test]
	fn terminator_detection_bel() {
		let term = b"\x07";
		let buf: Vec<u8> = b"text/plain\x07".to_vec();
		assert!(buf.ends_with(term));
	}

	#[test]
	fn terminator_detection_empty_buffer() {
		let term = b"\x1b\\";
		let buf: Vec<u8> = vec![];
		assert!(!buf.ends_with(term));
	}

	// ------------------------------------------------------------------
	// Integration: mock I/O round-trip
	// ------------------------------------------------------------------

	/// A simple writer that captures everything written to it.
	struct MockWriter {
		written: Vec<u8>,
	}

	impl MockWriter {
		fn new() -> Self { Self { written: Vec::new() } }
	}

	impl Write for MockWriter {
		fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
			self.written.extend_from_slice(buf);
			Ok(buf.len())
		}
		fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
	}

	#[test]
	fn mock_io_single_query_text_plain() {
		let query = osc7771::build_query("/tmp/hello.txt");
		let response = osc7771::build_response("text/plain");

		let mut writer = MockWriter::new();
		let mut reader = Cursor::new(response.clone());

		let result =
			query_with_response(&mut writer, &mut reader, &query, Duration::from_secs(5), b"\x07")
				.unwrap();

		// Verify Yazi sent the correct query bytes
		assert_eq!(writer.written, query);
		// Verify Yazi received and returned the full response
		assert_eq!(result, String::from_utf8_lossy(&response));
		// Verify the MIME type can be extracted
		assert_eq!(osc7771::parse_mime(&result), Some("text/plain"));
	}

	#[test]
	fn mock_io_single_query_image_png() {
		let query = osc7771::build_query("C:\\Users\\test\\photo.png");
		let response = osc7771::build_response("image/png");

		let mut writer = MockWriter::new();
		let mut reader = Cursor::new(response.clone());

		let result =
			query_with_response(&mut writer, &mut reader, &query, Duration::from_secs(5), b"\x07")
				.unwrap();

		assert_eq!(writer.written, query);
		assert_eq!(osc7771::parse_mime(&result), Some("image/png"));
	}

	#[test]
	fn mock_io_timeout_on_empty_reader() {
		let query = osc7771::build_query("/tmp/missing");
		let response: Vec<u8> = vec![]; // terminal never responds

		let mut writer = MockWriter::new();
		let mut reader = Cursor::new(response);

		let result = query_with_response(
			&mut writer,
			&mut reader,
			&query,
			Duration::from_millis(50),
			b"\x07",
		);

		assert!(result.is_err());
		assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
	}

	#[test]
	fn mock_io_eof_on_incomplete_response() {
		let query = osc7771::build_query("/tmp/slow");
		let response = b"\x1b]7771;text/pla".to_vec(); // no terminator - reader will hit EOF

		let mut writer = MockWriter::new();
		let mut reader = Cursor::new(response);

		let result = query_with_response(
			&mut writer,
			&mut reader,
			&query,
			Duration::from_millis(50),
			b"\x07",
		);

		assert!(result.is_err());
		// When the reader runs out of data before terminator, we get EOF
		assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
	}

	// ------------------------------------------------------------------
	// E2E: TCP socket round-trip (simulates real terminal I/O)
	//
	// These tests create a TCP loopback pair. One side acts as Yazi
	// (calls query_with_response), the other side acts as wintty
	// (reads the query, sends a response). This exercises real
	// socket I/O without needing a PTY.
	// ------------------------------------------------------------------

	/// A simulated terminal emulator that:
	/// 1. Reads a query from its connected stream
	/// 2. Extracts the file path from the OSC 7771 query
	/// 3. Looks up a fake MIME type based on extension
	/// 4. Sends back an OSC 7771 response
	fn spawn_mock_terminal(
		mut stream: TcpStream,
		mime_map: std::collections::HashMap<String, String>,
	) -> std::thread::JoinHandle<()> {
		std::thread::spawn(move || {
			let mut buf = [0u8; 4096];

			match stream.read(&mut buf) {
				Ok(n) if n > 0 => {
					let received = &buf[..n];

					// Verify it looks like an OSC 7771 query
					if !received.starts_with(osc7771::OSC_PREFIX) {
						return;
					}

					// Extract the path from the query
					let query_str = String::from_utf8_lossy(received);
					let path = &query_str[osc7771::OSC_PREFIX.len()..];
					let path = path.trim_end_matches('\x07');

					// Look up MIME type by extension, or default to octet-stream
					let mime = std::path::Path::new(path)
						.extension()
						.and_then(|ext| ext.to_str())
						.and_then(|ext| mime_map.get(ext))
						.map(|s| s.as_str())
						.unwrap_or("application/octet-stream");

					// Send the response
					let response = osc7771::build_response(mime);
					let _ = stream.write_all(&response);
					let _ = stream.flush();
				}
				_ => {}
			}
		})
	}

	fn create_tcp_pair() -> (TcpStream, TcpStream) {
		let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
		let addr = listener.local_addr().unwrap();

		let client = TcpStream::connect(addr).expect("connect to loopback");
		// Set a read timeout so the client doesn't block forever
		client
			.set_read_timeout(Some(Duration::from_secs(5)))
			.expect("set read timeout");

		let server = listener.accept().expect("accept connection").0;
		(client, server)
	}

	#[test]
	fn e2e_query_text_file() {
		let (yazi_side, terminal_side) = create_tcp_pair();

		let mime_map: std::collections::HashMap<String, String> = [
			("txt".to_owned(), "text/plain".to_owned()),
			("png".to_owned(), "image/png".to_owned()),
			("json".to_owned(), "application/json".to_owned()),
		]
		.into_iter()
		.collect();

		let terminal_thread = spawn_mock_terminal(terminal_side, mime_map);

		let query = osc7771::build_query("/tmp/readme.txt");
		let mut yazi_reader = yazi_side.try_clone().unwrap();
		let mut yazi_writer = yazi_side;

		let result = query_with_response(
			&mut yazi_writer,
			&mut yazi_reader,
			&query,
			Duration::from_secs(5),
			osc7771::TERMINATOR,
		)
		.expect("query should succeed");

		terminal_thread.join().expect("terminal thread should not panic");

		assert_eq!(osc7771::parse_mime(&result), Some("text/plain"));
	}

	#[test]
	fn e2e_query_image_file() {
		let (yazi_side, terminal_side) = create_tcp_pair();

		let mime_map: std::collections::HashMap<String, String> =
			[("png".to_owned(), "image/png".to_owned())].into_iter().collect();

		let terminal_thread = spawn_mock_terminal(terminal_side, mime_map);

		let query = osc7771::build_query("C:\\Users\\test\\photo.png");
		let mut yazi_reader = yazi_side.try_clone().unwrap();
		let mut yazi_writer = yazi_side;

		let result = query_with_response(
			&mut yazi_writer,
			&mut yazi_reader,
			&query,
			Duration::from_secs(5),
			osc7771::TERMINATOR,
		)
		.expect("query should succeed");

		terminal_thread.join().expect("terminal thread should not panic");

		assert_eq!(osc7771::parse_mime(&result), Some("image/png"));
	}

	#[test]
	fn e2e_query_json_file() {
		let (yazi_side, terminal_side) = create_tcp_pair();

		let mime_map: std::collections::HashMap<String, String> =
			[("json".to_owned(), "application/json".to_owned())].into_iter().collect();

		let terminal_thread = spawn_mock_terminal(terminal_side, mime_map);

		let query = osc7771::build_query("/home/user/data.json");
		let mut yazi_reader = yazi_side.try_clone().unwrap();
		let mut yazi_writer = yazi_side;

		let result = query_with_response(
			&mut yazi_writer,
			&mut yazi_reader,
			&query,
			Duration::from_secs(5),
			osc7771::TERMINATOR,
		)
		.expect("query should succeed");

		terminal_thread.join().expect("terminal thread should not panic");

		assert_eq!(osc7771::parse_mime(&result), Some("application/json"));
	}

	#[test]
	fn e2e_query_unknown_extension_falls_back_to_octet_stream() {
		let (yazi_side, terminal_side) = create_tcp_pair();

		let mime_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();

		let terminal_thread = spawn_mock_terminal(terminal_side, mime_map);

		let query = osc7771::build_query("/tmp/unknown.xyz");
		let mut yazi_reader = yazi_side.try_clone().unwrap();
		let mut yazi_writer = yazi_side;

		let result = query_with_response(
			&mut yazi_writer,
			&mut yazi_reader,
			&query,
			Duration::from_secs(5),
			osc7771::TERMINATOR,
		)
		.expect("query should succeed");

		terminal_thread.join().expect("terminal thread should not panic");

		assert_eq!(
			osc7771::parse_mime(&result),
			Some("application/octet-stream")
		);
	}

	#[test]
	fn e2e_verify_raw_bytes_sent_to_terminal() {
		let (yazi_side, terminal_side) = create_tcp_pair();

		// Terminal thread captures exact bytes received
		let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
		let captured_clone = captured.clone();

		let terminal_thread = std::thread::spawn(move || {
			let mut terminal_side = terminal_side;
			let mut buf = [0u8; 4096];
			let n = terminal_side.read(&mut buf).unwrap();
			let data = buf[..n].to_vec();
			*captured_clone.lock().unwrap() = data;

			// Send a response so the query doesn't time out
			let response = osc7771::build_response("text/plain");
			terminal_side.write_all(&response).unwrap();
			terminal_side.flush().unwrap();
		});

		let path = "/home/user/document.txt";
		let query = osc7771::build_query(path);
		let mut yazi_reader = yazi_side.try_clone().unwrap();
		let mut yazi_writer = yazi_side;

		query_with_response(
			&mut yazi_writer,
			&mut yazi_reader,
			&query,
			Duration::from_secs(5),
			osc7771::TERMINATOR,
		)
		.unwrap();

		terminal_thread.join().unwrap();

		let received = captured.lock().unwrap().clone();
		// Verify the terminal received exactly: ESC ] 7771 ; <path> BEL
		let expected = format!("\x1b]7771;{}\x07", path);
		assert_eq!(received, expected.as_bytes());
	}

	#[test]
	fn e2e_verify_raw_bytes_received_from_terminal() {
		let (yazi_side, terminal_side) = create_tcp_pair();

		let terminal_thread = std::thread::spawn(move || {
			let mut terminal_side = terminal_side;
			// Wait for the query first
			let mut buf = [0u8; 4096];
			let _ = terminal_side.read(&mut buf);

			// Send an explicit response
			let response = osc7771::build_response("video/mp4");
			terminal_side.write_all(&response).unwrap();
			terminal_side.flush().unwrap();
		});

		let query = osc7771::build_query("/media/video.mp4");
		let mut yazi_reader = yazi_side.try_clone().unwrap();
		let mut yazi_writer = yazi_side;

		let result = query_with_response(
			&mut yazi_writer,
			&mut yazi_reader,
			&query,
			Duration::from_secs(5),
			osc7771::TERMINATOR,
		)
		.unwrap();

		terminal_thread.join().unwrap();

		// Verify the raw response bytes
		assert_eq!(result, "\x1b]7771;video/mp4\x07");
		assert_eq!(osc7771::parse_mime(&result), Some("video/mp4"));
	}

	#[test]
	fn e2e_multiple_sequential_queries() {
		let files_and_mimes = vec![
			("/tmp/a.txt", "text/plain"),
			("/tmp/b.png", "image/png"),
			("/tmp/c.json", "application/json"),
			("/tmp/d.tar", "application/x-tar"),
		];

		for (path, expected_mime) in &files_and_mimes {
			let (yazi_side, terminal_side) = create_tcp_pair();

			let mime_map: std::collections::HashMap<String, String> = [
				("txt".to_owned(), "text/plain".to_owned()),
				("png".to_owned(), "image/png".to_owned()),
				("json".to_owned(), "application/json".to_owned()),
				("tar".to_owned(), "application/x-tar".to_owned()),
			]
			.into_iter()
			.collect();
			let mime_map_clone = mime_map.clone();

			let terminal_thread =
				{ spawn_mock_terminal(terminal_side, mime_map_clone) };

			let query = osc7771::build_query(path);
			let mut yazi_reader = yazi_side.try_clone().unwrap();
			let mut yazi_writer = yazi_side;

			let result = query_with_response(
				&mut yazi_writer,
				&mut yazi_reader,
				&query,
				Duration::from_secs(5),
				osc7771::TERMINATOR,
			)
			.expect(&format!("query for {} should succeed", path));

			terminal_thread.join().expect("terminal thread should not panic");

			assert_eq!(
				osc7771::parse_mime(&result),
				Some(*expected_mime),
				"mime for {} should be {}",
				path,
				expected_mime
			);
		}
	}

	// ------------------------------------------------------------------
	// Denial: terminal responds with empty OSC 7771 (fast rejection)
	// ------------------------------------------------------------------

	#[test]
	fn e2e_denial_response_returns_empty_mime() {
		let (yazi_side, terminal_side) = create_tcp_pair();

		let terminal_thread = std::thread::spawn(move || {
			let mut terminal_side = terminal_side;
			// Read the query
			let mut buf = [0u8; 4096];
			let _ = terminal_side.read(&mut buf);

			// Respond with empty OSC 7771 (denial)
			let denial = b"\x1b]7771;\x07";
			terminal_side.write_all(denial).unwrap();
			terminal_side.flush().unwrap();
		});

		let query = osc7771::build_query("/tmp/denied.txt");
		let mut yazi_reader = yazi_side.try_clone().unwrap();
		let mut yazi_writer = yazi_side;

		let result = query_with_response(
			&mut yazi_writer,
			&mut yazi_reader,
			&query,
			Duration::from_secs(5),
			osc7771::TERMINATOR,
		)
		.unwrap();

		terminal_thread.join().unwrap();

		// The response arrives (no timeout), but parsing returns None
		assert!(result.contains("\x1b]7771;"), "should contain OSC header");
		assert_eq!(osc7771::parse_mime(&result), None, "empty mime should parse as None");
	}

	#[test]
	fn osc7771_empty_mime_parses_as_none() {
		assert_eq!(osc7771::parse_mime("\x1b]7771;\x07"), None);
	}
}
