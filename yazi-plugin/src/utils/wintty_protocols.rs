use std::io::{Read, Write};

use super::Utils;

// ===================================================================
// OSC 7772 — Native File Open / Launch
//
// | Direction  | Format                                            |
// |------------|---------------------------------------------------|
// | Request    | OSC 7772 ; <path> [ ; <verb> ] BEL              |
// | Response   | OSC 7772 ; OK BEL                                 |
// | Response   | OSC 7772 ; ERROR ; <detail> BEL                  |
//
// Verbs: open (default), edit, explore, print, runas
// Uses ShellExecuteEx on Windows for proper file association handling.
// ===================================================================

pub mod osc7772 {
	const ST: u8 = 0x07;

	/// Build a file open request with default verb ("open").
	pub fn build_open(path: &str) -> Vec<u8> {
		format!("\x1b]7772;{};open\x07", path).into_bytes()
	}

	/// Build a file open request with a specific verb.
	pub fn build_open_with_verb(path: &str, verb: &str) -> Vec<u8> {
		format!("\x1b]7772;{};{}\x07", path, verb).into_bytes()
	}

	/// Parse a file open request. Returns (path, verb).
	pub fn parse_request(data: &str) -> Option<(&str, &str)> {
		let prefix = "\x1b]7772;";
		let inner = data.trim().strip_prefix(prefix)?.trim_end_matches(ST as char);
		let (path, rest) = inner.split_once(';').unwrap_or((inner, "open"));
		let verb = rest.trim_end_matches(ST as char);
		if path.is_empty() {
			return None;
		}
		Some((path, verb))
	}

	/// Build an OK response.
	pub fn build_ok() -> String { "\x1b]7772;OK\x07".to_owned() }

	/// Build an error response.
	pub fn build_error(detail: &str) -> String {
		format!("\x1b]7772;ERROR;{}\x07", detail)
	}

	/// Parse a response. Returns Ok(()) or Err(detail).
	pub fn parse_response(data: &str) -> Result<(), String> {
		let prefix = "\x1b]7772;";
		let inner = data.trim().strip_prefix(prefix).unwrap_or(data).trim_end_matches(ST as char);
		if inner.starts_with("OK") {
			Ok(())
		} else if let Some(detail) = inner.strip_prefix("ERROR;") {
			Err(detail.to_owned())
		} else {
			Err(format!("unexpected response: {}", inner))
		}
	}
}

// ===================================================================
// OSC 7773 — Shell Icon Query
//
// | Direction  | Format                                       |
// |------------|----------------------------------------------|
// | Request    | OSC 7773 ; <path> ; <max_w> ; <max_h> BEL  |
// | Response   | OSC 7773 ; <size> ; <base64-png-data> BEL  |
// | No icon    | OSC 7773 ; 0 BEL                            |
//
// The terminal extracts the native OS shell icon for the file,
// scales it to fit max_w × max_h, and returns PNG data.
// ===================================================================

pub mod osc7773 {
	const ST: u8 = 0x07;

	/// Build an icon query for a file path at a given max size.
	pub fn build_query(path: &str, max_w: u16, max_h: u16) -> Vec<u8> {
		format!("\x1b]7773;{};{};{}\x07", path, max_w, max_h).into_bytes()
	}

	/// Parse an icon query. Returns (path, max_w, max_h).
	pub fn parse_query(data: &str) -> Option<(String, u16, u16)> {
		let prefix = "\x1b]7773;";
		let inner = data.trim().strip_prefix(prefix)?.trim_end_matches(ST as char);
		let mut parts = inner.splitn(3, ';');
		let path = parts.next()?.to_owned();
		let w: u16 = parts.next()?.parse().ok()?;
		let h: u16 = parts.next()?.parse().ok()?;
		Some((path, w, h))
	}

	/// Build an icon response with raw data (base64-encoded).
	pub fn build_response(data: &[u8]) -> String {
		let b64 = base64_encode(data);
		format!("\x1b]7773;{};{}\x07", data.len(), b64)
	}

	/// Build a "no icon" response.
	pub fn build_response_none() -> String { "\x1b]7773;0\x07".to_owned() }

	/// Parse an icon response. Returns Some(data) or Some(vec![]) for none.
	pub fn parse_response(data: &str) -> Option<Vec<u8>> {
		let prefix = "\x1b]7773;";
		let inner = data.trim().strip_prefix(prefix)?.trim_end_matches(ST as char);
		let (size_str, rest) = inner.split_once(';').unwrap_or((inner, ""));
		let size: usize = size_str.parse().ok()?;
		if size == 0 || rest.is_empty() {
			return Some(Vec::new());
		}
		base64_decode(rest)
	}

	fn base64_encode(data: &[u8]) -> String {
		const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
		let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
		let mut i = 0;
		while i + 2 < data.len() {
			let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8) | data[i + 2] as u32;
			out.push(CHARS[((n >> 18) & 0x3F) as usize] as char);
			out.push(CHARS[((n >> 12) & 0x3F) as usize] as char);
			out.push(CHARS[((n >> 6) & 0x3F) as usize] as char);
			out.push(CHARS[(n & 0x3F) as usize] as char);
			i += 3;
		}
		if i + 1 < data.len() {
			let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8);
			out.push(CHARS[((n >> 18) & 0x3F) as usize] as char);
			out.push(CHARS[((n >> 12) & 0x3F) as usize] as char);
			out.push(CHARS[((n >> 6) & 0x3F) as usize] as char);
			out.push('=');
		} else if i < data.len() {
			let n = (data[i] as u32) << 16;
			out.push(CHARS[((n >> 18) & 0x3F) as usize] as char);
			out.push(CHARS[((n >> 12) & 0x3F) as usize] as char);
			out.push_str("==");
		}
		out
	}

	fn base64_decode(input: &str) -> Option<Vec<u8>> {
		const TABLE: [i8; 128] = [
			-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
			-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
			-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,62,-1,-1,-1,63,
			52,53,54,55,56,57,58,59,60,61,-1,-1,-1,-1,-1,-1,
			-1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9,10,11,12,13,14,
			15,16,17,18,19,20,21,22,23,24,25,-1,-1,-1,-1,-1,
			-1,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,
			41,42,43,44,45,46,47,48,49,50,51,-1,-1,-1,-1,-1,
		];
		let input = input.trim_end_matches('=');
		let mut out = Vec::with_capacity(input.len() * 3 / 4);
		let mut buf: u32 = 0;
		let mut bits = 0u32;
		for &b in input.as_bytes() {
			if b >= 128 {
				return None;
			}
			let val = TABLE[b as usize];
			if val < 0 {
				return None;
			}
			buf = (buf << 6) | val as u32;
			bits += 6;
			if bits >= 8 {
				bits -= 8;
				out.push((buf >> bits) as u8);
			}
		}
		Some(out)
	}
}

// ===================================================================
// OSC 7774 — Rich Clipboard
//
// | Direction  | Format                                              |
// |------------|-----------------------------------------------------|
// | Query      | OSC 7774 ; QUERY BEL                                |
// | Copy       | OSC 7774 ; COPY ; <path1> [ ; <path2> ... ] BEL    |
// | Cut        | OSC 7774 ; CUT ; <path1> [ ; <path2> ... ] BEL     |
// | Paste      | OSC 7774 ; PASTE ; <dest_dir> BEL                   |
// | Response   | OSC 7774 ; OK [ ; <detail> ] BEL                    |
// | Response   | OSC 7774 ; ERROR [ ; <detail> ] BEL                 |
// | Query resp | OSC 7774 ; FILES ; <path1> [ ; <path2> ... ] BEL   |
// | Query resp | OSC 7774 ; TEXT ; <text> BEL                        |
// | Query resp | OSC 7774 ; EMPTY BEL                                |
// ===================================================================

pub mod osc7774 {
	const ST: u8 = 0x07;

	pub fn build_query() -> Vec<u8> { b"\x1b]7774;QUERY\x07".to_vec() }

	pub fn build_copy(paths: &[&str]) -> Vec<u8> {
		format!("\x1b]7774;COPY;{}\x07", paths.join(";")).into_bytes()
	}

	pub fn build_cut(paths: &[&str]) -> Vec<u8> {
		format!("\x1b]7774;CUT;{}\x07", paths.join(";")).into_bytes()
	}

	pub fn build_paste(dest_dir: &str) -> Vec<u8> {
		format!("\x1b]7774;PASTE;{}\x07", dest_dir).into_bytes()
	}

	#[derive(Debug, PartialEq)]
	pub enum ClipAction<'a> {
		Query,
		Copy(Vec<&'a str>),
		Cut(Vec<&'a str>),
		Paste(&'a str),
	}

	pub fn parse_command(data: &str) -> Option<ClipAction<'_>> {
		let prefix = "\x1b]7774;";
		let inner = data.trim().strip_prefix(prefix)?.trim_end_matches(ST as char);
		let mut parts = inner.splitn(2, ';');
		let action = parts.next()?;
		let rest = parts.next().unwrap_or("");

		match action {
			"QUERY" => Some(ClipAction::Query),
			"COPY" => Some(ClipAction::Copy(rest.split(';').filter(|s| !s.is_empty()).collect())),
			"CUT" => Some(ClipAction::Cut(rest.split(';').filter(|s| !s.is_empty()).collect())),
			"PASTE" if !rest.is_empty() => Some(ClipAction::Paste(rest)),
			_ => None,
		}
	}

	pub fn build_response_files(paths: &[&str]) -> String {
		format!("\x1b]7774;FILES;{}\x07", paths.join(";"))
	}

	pub fn build_response_text(text: &str) -> String {
		format!("\x1b]7774;TEXT;{}\x07", text)
	}

	pub fn build_response_empty() -> String { "\x1b]7774;EMPTY\x07".to_owned() }

	pub fn build_response_ok() -> String { "\x1b]7774;OK\x07".to_owned() }

	pub fn build_response_error(detail: &str) -> String {
		format!("\x1b]7774;ERROR;{}\x07", detail)
	}

	#[derive(Debug, PartialEq)]
	pub enum ClipResponse<'a> {
		Files(Vec<&'a str>),
		Text(&'a str),
		Empty,
		Ok,
		Error(&'a str),
	}

	pub fn parse_response(data: &str) -> Option<ClipResponse<'_>> {
		let prefix = "\x1b]7774;";
		let inner = data.trim().strip_prefix(prefix)?.trim_end_matches(ST as char);
		let mut parts = inner.splitn(2, ';');
		let kind = parts.next()?;
		let rest = parts.next().unwrap_or("");

		match kind {
			"FILES" => Some(ClipResponse::Files(rest.split(';').filter(|s| !s.is_empty()).collect())),
			"TEXT" => Some(ClipResponse::Text(rest)),
			"EMPTY" => Some(ClipResponse::Empty),
			"OK" => Some(ClipResponse::Ok),
			"ERROR" => Some(ClipResponse::Error(rest)),
			_ => None,
		}
	}
}

// ===================================================================
// OSC 7775 — Native Notifications
//
// | Direction  | Format                                                    |
// |------------|-----------------------------------------------------------|
// | Notify     | OSC 7775 ; <title> ; <body> [ ; <progress_pct> ] BEL     |
// | Dismiss    | OSC 7775 ; DISMISS BEL                                    |
// | Response   | OSC 7775 ; OK [ ; <action> ] BEL                         |
//
// <progress_pct> is 0-100, or omitted for indeterminate.
// Response is optional — fire-and-forget is valid.
// ===================================================================

pub mod osc7775 {
	const ST: u8 = 0x07;

	pub fn build_notify(title: &str, body: &str) -> Vec<u8> {
		format!("\x1b]7775;{};{}\x07", title, body).into_bytes()
	}

	pub fn build_notify_with_progress(title: &str, body: &str, progress: u8) -> Vec<u8> {
		format!("\x1b]7775;{};{};{}\x07", title, body, progress.min(100)).into_bytes()
	}

	pub fn build_dismiss() -> Vec<u8> { b"\x1b]7775;DISMISS\x07".to_vec() }

	pub fn build_response_ok(action: &str) -> String {
		format!("\x1b]7775;OK;{}\x07", action)
	}

	#[derive(Debug, PartialEq)]
	pub struct NotifyParams<'a> {
		pub title: &'a str,
		pub body: &'a str,
		pub progress: Option<u8>,
	}

	#[derive(Debug, PartialEq)]
	pub enum NotifyCommand<'a> {
		Notify(NotifyParams<'a>),
		Dismiss,
	}

	pub fn parse_command(data: &str) -> Option<NotifyCommand<'_>> {
		let prefix = "\x1b]7775;";
		let inner = data.trim().strip_prefix(prefix)?.trim_end_matches(ST as char);

		if inner == "DISMISS" {
			return Some(NotifyCommand::Dismiss);
		}

		let mut parts = inner.splitn(3, ';');
		let title = parts.next()?;
		let body = parts.next()?;
		let progress = parts.next().and_then(|s| s.parse::<u8>().ok());

		Some(NotifyCommand::Notify(NotifyParams { title, body, progress }))
	}
}

// ===================================================================
// Tests
// ===================================================================

#[cfg(test)]
mod tests {
	use super::*;
	use std::io::{Read, Write};
	use std::net::{TcpListener, TcpStream};
	use std::time::Duration;

	fn tcp_pair() -> (TcpStream, TcpStream) {
		let listener = TcpListener::bind("127.0.0.1:0").unwrap();
		let addr = listener.local_addr().unwrap();
		let client = TcpStream::connect(addr).unwrap();
		client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
		let server = listener.accept().unwrap().0;
		server.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
		(client, server)
	}

	fn read_until_bel(stream: &mut TcpStream) -> String {
		let mut buf = Vec::new();
		let mut byte = [0u8; 1];
		loop {
			match stream.read(&mut byte) {
				Ok(0) => break,
				Ok(_) => {
					buf.push(byte[0]);
					if byte[0] == 0x07 {
						break;
					}
				}
				Err(_) => break,
			}
		}
		String::from_utf8_lossy(&buf).into_owned()
	}

	// ------------------------------------------------------------------
	// OSC 7772 — Native File Open
	// ------------------------------------------------------------------

	#[test]
	fn osc7772_open_format() {
		let msg = osc7772::build_open("C:\\Users\\test\\doc.pdf");
		let s = String::from_utf8(msg).unwrap();
		assert_eq!(&s, "\x1b]7772;C:\\Users\\test\\doc.pdf;open\x07");
	}

	#[test]
	fn osc7772_explore_verb() {
		let msg = osc7772::build_open_with_verb("C:\\Users\\test", "explore");
		let s = String::from_utf8(msg).unwrap();
		assert_eq!(&s, "\x1b]7772;C:\\Users\\test;explore\x07");
	}

	#[test]
	fn osc7772_parse_open() {
		let msg = osc7772::build_open("/tmp/file.txt");
		let s = String::from_utf8(msg).unwrap();
		let (path, verb) = osc7772::parse_request(&s).unwrap();
		assert_eq!(path, "/tmp/file.txt");
		assert_eq!(verb, "open");
	}

	#[test]
	fn osc7772_parse_edit() {
		let msg = osc7772::build_open_with_verb("/tmp/file.txt", "edit");
		let s = String::from_utf8(msg).unwrap();
		let (path, verb) = osc7772::parse_request(&s).unwrap();
		assert_eq!(path, "/tmp/file.txt");
		assert_eq!(verb, "edit");
	}

	#[test]
	fn osc7772_response_ok() {
		assert_eq!(osc7772::parse_response(&osc7772::build_ok()), Ok(()));
	}

	#[test]
	fn osc7772_response_error() {
		let resp = osc7772::build_error("no default handler");
		assert_eq!(osc7772::parse_response(&resp), Err("no default handler".to_owned()));
	}

	#[test]
	fn osc7772_e2e_open_file() {
		let (client, server) = tcp_pair();
		let terminal = std::thread::spawn(move || {
			let mut server = server;
			let msg = read_until_bel(&mut server);
			let (path, verb) = osc7772::parse_request(&msg).unwrap();
			assert_eq!(path, "C:\\Users\\test\\doc.pdf");
			assert_eq!(verb, "open");
			server.write_all(osc7772::build_ok().as_bytes()).unwrap();
			server.flush().unwrap();
		});

		let mut writer = client;
		let mut reader = writer.try_clone().unwrap();
		let msg = osc7772::build_open("C:\\Users\\test\\doc.pdf");
		writer.write_all(&msg).unwrap();
		writer.flush().unwrap();

		let resp = read_until_bel(&mut reader);
		assert_eq!(osc7772::parse_response(&resp), Ok(()));
		terminal.join().unwrap();
	}

	#[test]
	fn osc7772_e2e_open_error() {
		let (client, server) = tcp_pair();
		let terminal = std::thread::spawn(move || {
			let mut server = server;
			let msg = read_until_bel(&mut server);
			let _ = osc7772::parse_request(&msg);
			server.write_all(osc7772::build_error("no handler").as_bytes()).unwrap();
			server.flush().unwrap();
		});

		let mut writer = client;
		let mut reader = writer.try_clone().unwrap();
		writer.write_all(&osc7772::build_open("/tmp/unknown.xyz")).unwrap();
		writer.flush().unwrap();

		let resp = read_until_bel(&mut reader);
		assert_eq!(osc7772::parse_response(&resp), Err("no handler".to_owned()));
		terminal.join().unwrap();
	}

	// ------------------------------------------------------------------
	// OSC 7773 — Shell Icons
	// ------------------------------------------------------------------

	#[test]
	fn osc7773_query_roundtrip() {
		let q = osc7773::build_query("/tmp/photo.png", 64, 64);
		let s = String::from_utf8(q).unwrap();
		let (path, w, h) = osc7773::parse_query(&s).unwrap();
		assert_eq!(path, "/tmp/photo.png");
		assert_eq!(w, 64);
		assert_eq!(h, 64);
	}

	#[test]
	fn osc7773_response_with_data() {
		let png = b"\x89PNG\r\n\x1a\n";
		let resp = osc7773::build_response(png);
		let decoded = osc7773::parse_response(&resp).unwrap();
		assert_eq!(decoded, png.to_vec());
	}

	#[test]
	fn osc7773_response_none() {
		let resp = osc7773::build_response_none();
		let decoded = osc7773::parse_response(&resp).unwrap();
		assert!(decoded.is_empty());
	}

	#[test]
	fn osc7773_e2e_icon_query() {
		let (client, server) = tcp_pair();
		let terminal = std::thread::spawn(move || {
			let mut server = server;
			let query = read_until_bel(&mut server);
			let (_, w, h) = osc7773::parse_query(&query).unwrap();
			assert_eq!(w, 16);
			assert_eq!(h, 16);
			let fake_png = b"FAKE_PNG_DATA";
			server.write_all(osc7773::build_response(fake_png).as_bytes()).unwrap();
			server.flush().unwrap();
		});

		let mut writer = client;
		let mut reader = writer.try_clone().unwrap();
		writer.write_all(&osc7773::build_query("/tmp/icon.png", 16, 16)).unwrap();
		writer.flush().unwrap();

		let resp = read_until_bel(&mut reader);
		let icon_data = osc7773::parse_response(&resp).unwrap();
		assert_eq!(icon_data, b"FAKE_PNG_DATA".to_vec());
		terminal.join().unwrap();
	}

	#[test]
	fn base64_roundtrip() {
		let data: Vec<u8> = (0..=255).collect();
		let resp = osc7773::build_response(&data);
		let decoded = osc7773::parse_response(&resp).unwrap();
		assert_eq!(decoded, data);
	}

	#[test]
	fn base64_empty() {
		let resp = osc7773::build_response(&[]);
		let decoded = osc7773::parse_response(&resp).unwrap();
		assert!(decoded.is_empty());
	}

	// ------------------------------------------------------------------
	// OSC 7774 — Rich Clipboard
	// ------------------------------------------------------------------

	#[test]
	fn osc7774_query() {
		let cmd = osc7774::build_query();
		let s = String::from_utf8(cmd).unwrap();
		assert_eq!(osc7774::parse_command(&s), Some(osc7774::ClipAction::Query));
	}

	#[test]
	fn osc7774_copy() {
		let cmd = osc7774::build_copy(&["/tmp/a.txt", "/tmp/b.txt"]);
		let s = String::from_utf8(cmd).unwrap();
		assert_eq!(osc7774::parse_command(&s), Some(osc7774::ClipAction::Copy(vec!["/tmp/a.txt", "/tmp/b.txt"])));
	}

	#[test]
	fn osc7774_cut() {
		let cmd = osc7774::build_cut(&["/tmp/c.txt"]);
		let s = String::from_utf8(cmd).unwrap();
		assert_eq!(osc7774::parse_command(&s), Some(osc7774::ClipAction::Cut(vec!["/tmp/c.txt"])));
	}

	#[test]
	fn osc7774_paste() {
		let cmd = osc7774::build_paste("/home/user/docs");
		let s = String::from_utf8(cmd).unwrap();
		assert_eq!(osc7774::parse_command(&s), Some(osc7774::ClipAction::Paste("/home/user/docs")));
	}

	#[test]
	fn osc7774_response_files() {
		let resp = osc7774::build_response_files(&["/tmp/a.txt", "/tmp/b.txt"]);
		assert_eq!(osc7774::parse_response(&resp), Some(osc7774::ClipResponse::Files(vec!["/tmp/a.txt", "/tmp/b.txt"])));
	}

	#[test]
	fn osc7774_response_text() {
		assert_eq!(osc7774::parse_response(&osc7774::build_response_text("hello")), Some(osc7774::ClipResponse::Text("hello")));
	}

	#[test]
	fn osc7774_response_empty() {
		assert_eq!(osc7774::parse_response(&osc7774::build_response_empty()), Some(osc7774::ClipResponse::Empty));
	}

	#[test]
	fn osc7774_response_ok() {
		assert_eq!(osc7774::parse_response(&osc7774::build_response_ok()), Some(osc7774::ClipResponse::Ok));
	}

	#[test]
	fn osc7774_response_error() {
		assert_eq!(osc7774::parse_response(&osc7774::build_response_error("denied")), Some(osc7774::ClipResponse::Error("denied")));
	}

	#[test]
	fn osc7774_e2e_copy_paste_cycle() {
		let (client, server) = tcp_pair();
		let terminal = std::thread::spawn(move || {
			let mut server = server;

			// 1. COPY
			let copy_msg = read_until_bel(&mut server);
			assert_eq!(osc7774::parse_command(&copy_msg), Some(osc7774::ClipAction::Copy(vec!["/tmp/file.txt"])));
			server.write_all(osc7774::build_response_ok().as_bytes()).unwrap();
			server.flush().unwrap();

			// 2. QUERY
			let query_msg = read_until_bel(&mut server);
			assert_eq!(osc7774::parse_command(&query_msg), Some(osc7774::ClipAction::Query));
			server.write_all(osc7774::build_response_files(&["/tmp/file.txt"]).as_bytes()).unwrap();
			server.flush().unwrap();

			// 3. PASTE
			let paste_msg = read_until_bel(&mut server);
			assert_eq!(osc7774::parse_command(&paste_msg), Some(osc7774::ClipAction::Paste("/home/user/docs")));
			server.write_all(osc7774::build_response_ok().as_bytes()).unwrap();
			server.flush().unwrap();
		});

		let mut writer = client;
		let mut reader = writer.try_clone().unwrap();

		// Copy
		writer.write_all(&osc7774::build_copy(&["/tmp/file.txt"])).unwrap();
		writer.flush().unwrap();
		let ok = read_until_bel(&mut reader);
		assert_eq!(osc7774::parse_response(&ok), Some(osc7774::ClipResponse::Ok));

		// Query
		writer.write_all(&osc7774::build_query()).unwrap();
		writer.flush().unwrap();
		let qr = read_until_bel(&mut reader);
		assert_eq!(osc7774::parse_response(&qr), Some(osc7774::ClipResponse::Files(vec!["/tmp/file.txt"])));

		// Paste
		writer.write_all(&osc7774::build_paste("/home/user/docs")).unwrap();
		writer.flush().unwrap();
		let pr = read_until_bel(&mut reader);
		assert_eq!(osc7774::parse_response(&pr), Some(osc7774::ClipResponse::Ok));

		terminal.join().unwrap();
	}

	// ------------------------------------------------------------------
	// OSC 7775 — Notifications
	// ------------------------------------------------------------------

	#[test]
	fn osc7775_notify_format() {
		let n = osc7775::build_notify("Copy Complete", "5 files copied");
		let s = String::from_utf8(n).unwrap();
		assert_eq!(&s, "\x1b]7775;Copy Complete;5 files copied\x07");
	}

	#[test]
	fn osc7775_notify_with_progress() {
		let n = osc7775::build_notify_with_progress("Extracting", "archive.tar.gz", 75);
		let s = String::from_utf8(n).unwrap();
		assert_eq!(&s, "\x1b]7775;Extracting;archive.tar.gz;75\x07");
	}

	#[test]
	fn osc7775_dismiss() {
		let d = osc7775::build_dismiss();
		let s = String::from_utf8(d).unwrap();
		assert_eq!(&s, "\x1b]7775;DISMISS\x07");
	}

	#[test]
	fn osc7775_parse_notify() {
		let n = osc7775::build_notify("Title", "Body");
		let s = String::from_utf8(n).unwrap();
		let cmd = osc7775::parse_command(&s).unwrap();
		match cmd {
			osc7775::NotifyCommand::Notify(p) => {
				assert_eq!(p.title, "Title");
				assert_eq!(p.body, "Body");
				assert_eq!(p.progress, None);
			}
			osc7775::NotifyCommand::Dismiss => panic!("expected Notify"),
		}
	}

	#[test]
	fn osc7775_parse_progress() {
		let n = osc7775::build_notify_with_progress("T", "B", 42);
		let s = String::from_utf8(n).unwrap();
		let cmd = osc7775::parse_command(&s).unwrap();
		match cmd {
			osc7775::NotifyCommand::Notify(p) => assert_eq!(p.progress, Some(42)),
			osc7775::NotifyCommand::Dismiss => panic!("expected Notify"),
		}
	}

	#[test]
	fn osc7775_parse_dismiss() {
		let d = osc7775::build_dismiss();
		let s = String::from_utf8(d).unwrap();
		assert_eq!(osc7775::parse_command(&s), Some(osc7775::NotifyCommand::Dismiss));
	}

	#[test]
	fn osc7775_progress_clamped() {
		let n = osc7775::build_notify_with_progress("T", "B", 255);
		let s = String::from_utf8(n).unwrap();
		match osc7775::parse_command(&s).unwrap() {
			osc7775::NotifyCommand::Notify(p) => assert_eq!(p.progress, Some(100)),
			osc7775::NotifyCommand::Dismiss => panic!("expected Notify"),
		}
	}

	#[test]
	fn osc7775_e2e_notification() {
		let (client, server) = tcp_pair();
		let terminal = std::thread::spawn(move || {
			let mut server = server;
			let msg = read_until_bel(&mut server);
			match osc7775::parse_command(&msg).unwrap() {
				osc7775::NotifyCommand::Notify(p) => {
					assert_eq!(p.title, "Copy Complete");
					assert_eq!(p.body, "5 files copied");
					assert_eq!(p.progress, Some(100));
				}
				osc7775::NotifyCommand::Dismiss => panic!("expected Notify"),
			}
		});

		let mut writer = client;
		let n = osc7775::build_notify_with_progress("Copy Complete", "5 files copied", 100);
		writer.write_all(&n).unwrap();
		writer.flush().unwrap();
		drop(writer);
		terminal.join().unwrap();
	}
}
