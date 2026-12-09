//! A loopback PostgreSQL server for the module's spec, unit tests and unit benches: the wire protocol's startup and
//! its extended query protocol (Parse, Describe, Bind, Execute, Sync, Close), answering the statements a test
//! registers and recording what each one was sent. It listens on 127.0.0.1 on a free port, one thread per
//! connection, and never leaves the machine.
//!
//! It is not a database: it has no tables and runs no SQL. A statement is answered by its exact text. Text a test did
//! not register is refused the way a server refuses SQL it cannot parse (SQLSTATE `42601`, at Parse), so a test that
//! asks the wrong thing fails rather than passing on silence. What it does check is the client's half of the
//! protocol: the parameter types the module binds (`Seen::types`), their bytes (`Seen::values`), and how the module
//! reads every kind of value the server sends in the binary format sqlx asks for.
//!
//! Included, with `#[path]`, by `tests/spec.rs`, `src/lib_tests.rs` and `benches/units.rs`; each uses a part of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

/// A type's OID and name, as `pg_type` has them (the ones sqlx knows without asking the server).
pub const TYPES: &[(&str, u32)] = &[
    ("bool", 16),
    ("bytea", 17),
    ("name", 19),
    ("int8", 20),
    ("int2", 21),
    ("int4", 23),
    ("text", 25),
    ("float4", 700),
    ("float8", 701),
    ("unknown", 705),
    ("bpchar", 1042),
    ("varchar", 1043),
    ("numeric", 1700),
    ("jsonb", 3802),
];

/// The OID of a type by its `pg_type` name.
pub fn oid(name: &str) -> u32 {
    TYPES
        .iter()
        .find(|(known, _)| *known == name)
        .unwrap_or_else(|| panic!("the fixture does not know the type {name}"))
        .1
}

/// The `pg_type` name of an OID (what a `Seen::types` entry is called in a story).
pub fn type_name(oid: u32) -> String {
    TYPES
        .iter()
        .find(|(_, known)| *known == oid)
        .map_or_else(|| format!("oid {oid}"), |(name, _)| (*name).to_owned())
}

/// A value in the binary format of its type, as a server sends it: `None` is `NULL`. The text is the value's
/// spelling: a number, `true` or `false`, plain text, or `\x` and hex for bytes (also for a column of any type, to
/// send bytes that are no value of it).
pub fn encode(type_name: &str, text: &str) -> Option<Vec<u8>> {
    if text == "NULL" {
        return None;
    }
    if let Some(hex) = text.strip_prefix("\\x") {
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex digits"))
            .collect();
        return Some(bytes);
    }
    Some(match type_name {
        "bool" => vec![u8::from(text == "true")],
        "int2" => text.parse::<i16>().expect("an int2").to_be_bytes().to_vec(),
        "int4" => text.parse::<i32>().expect("an int4").to_be_bytes().to_vec(),
        "int8" => text.parse::<i64>().expect("an int8").to_be_bytes().to_vec(),
        "float4" => text
            .parse::<f32>()
            .expect("a float4")
            .to_be_bytes()
            .to_vec(),
        "float8" => text
            .parse::<f64>()
            .expect("a float8")
            .to_be_bytes()
            .to_vec(),
        _ => text.as_bytes().to_vec(),
    })
}

/// What a statement is answered with.
#[derive(Clone)]
pub enum Reply {
    /// Rows (none for a statement that returns none) and the command tag that ends them (`INSERT 0 1`).
    Rows {
        columns: Vec<(String, u32)>,
        rows: Vec<Vec<Option<Vec<u8>>>>,
        tag: String,
    },
    /// An `ErrorResponse` when the statement is executed: its SQLSTATE and message.
    Error { code: String, message: String },
    /// The connection is closed when the statement is executed.
    Hangup,
}

impl Reply {
    /// A statement that changes `tag` and returns no rows.
    pub fn command(tag: &str) -> Self {
        Self::Rows {
            columns: Vec::new(),
            rows: Vec::new(),
            tag: tag.to_owned(),
        }
    }
}

/// One statement as the client sent it: its text, the types it bound its parameters as and their bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub sql: String,
    pub types: Vec<u32>,
    pub values: Vec<Option<Vec<u8>>>,
}

#[derive(Default)]
struct State {
    replies: HashMap<String, Reply>,
    seen: Vec<Seen>,
    connections: usize,
}

/// A running fixture server.
#[derive(Clone)]
pub struct Server {
    pub port: u16,
    state: Arc<Mutex<State>>,
}

impl Server {
    /// Starts a server on a free loopback port; it serves until the process ends.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the fixture binds a loopback port");
        let port = listener.local_addr().expect("address").port();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                shared.lock().expect("state").connections += 1;
                let state = Arc::clone(&shared);
                thread::spawn(move || {
                    let _ = serve(stream, &state);
                });
            }
        });
        Self { port, state }
    }

    /// The URL of the database `fixture` on this server, as a script gives it to `open`.
    pub fn url(&self) -> String {
        format!("postgres://fixture@127.0.0.1:{}/fixture", self.port)
    }

    /// Answers `sql` with `reply` from now on.
    pub fn answer(&self, sql: &str, reply: Reply) {
        self.state
            .lock()
            .expect("state")
            .replies
            .insert(sql.to_owned(), reply);
    }

    /// Every statement executed so far, in order (a statement is recorded when its parameters are bound).
    pub fn seen(&self) -> Vec<Seen> {
        self.state.lock().expect("state").seen.clone()
    }

    /// How many connections the server has accepted.
    pub fn connections(&self) -> usize {
        self.state.lock().expect("state").connections
    }
}

/// A loopback port nothing listens on.
pub fn closed_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("address")
        .port()
}

/// A loopback port whose server accepts every connection and says nothing, ever, or, with `bytes`, answers whatever
/// the client sends first with them and closes. Returns its port.
pub fn raw_port(bytes: Option<&'static [u8]>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("the fixture binds a loopback port");
    let port = listener.local_addr().expect("address").port();
    thread::spawn(move || {
        let mut held = Vec::new();
        for mut stream in listener.incoming().flatten() {
            match bytes {
                Some(bytes) => {
                    let _ = stream.read(&mut [0_u8; 4096]);
                    let _ = stream.write_all(bytes);
                }
                None => held.push(stream),
            }
        }
    });
    port
}

fn read_message(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut kind = [0_u8; 1];
    stream.read_exact(&mut kind)?;
    let mut length = [0_u8; 4];
    stream.read_exact(&mut length)?;
    let mut body = vec![0_u8; u32::from_be_bytes(length) as usize - 4];
    stream.read_exact(&mut body)?;
    Ok((kind[0], body))
}

fn message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![kind];
    out.extend_from_slice(&(body.len() as u32 + 4).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn error(code: &str, text: &str) -> Vec<u8> {
    let mut body = Vec::new();
    for (field, value) in [(b'S', "ERROR"), (b'V', "ERROR"), (b'C', code), (b'M', text)] {
        body.push(field);
        body.extend_from_slice(value.as_bytes());
        body.push(0);
    }
    body.push(0);
    message(b'E', &body)
}

/// A NUL-terminated string at the start of `bytes`, and what follows it.
fn cstr(bytes: &[u8]) -> (String, &[u8]) {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .expect("a terminated string");
    (
        String::from_utf8_lossy(&bytes[..end]).into_owned(),
        &bytes[end + 1..],
    )
}

fn int16(bytes: &[u8]) -> (usize, &[u8]) {
    (
        u16::from_be_bytes([bytes[0], bytes[1]]) as usize,
        &bytes[2..],
    )
}

fn int32(bytes: &[u8]) -> (i32, &[u8]) {
    (
        i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        &bytes[4..],
    )
}

fn row_description(columns: &[(String, u32)]) -> Vec<u8> {
    let mut body = (columns.len() as u16).to_be_bytes().to_vec();
    for (name, oid) in columns {
        body.extend_from_slice(name.as_bytes());
        body.push(0);
        body.extend_from_slice(&0_i32.to_be_bytes()); // table
        body.extend_from_slice(&0_i16.to_be_bytes()); // column number
        body.extend_from_slice(&oid.to_be_bytes());
        body.extend_from_slice(&(-1_i16).to_be_bytes()); // size
        body.extend_from_slice(&(-1_i32).to_be_bytes()); // modifier
        body.extend_from_slice(&0_i16.to_be_bytes()); // text format: the client chooses at Bind
    }
    message(b'T', &body)
}

fn data_row(row: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut body = (row.len() as u16).to_be_bytes().to_vec();
    for value in row {
        match value {
            None => body.extend_from_slice(&(-1_i32).to_be_bytes()),
            Some(bytes) => {
                body.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
                body.extend_from_slice(bytes);
            }
        }
    }
    message(b'D', &body)
}

/// A prepared statement of one connection.
struct Statement {
    sql: String,
    types: Vec<u32>,
}

fn serve(mut stream: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    // startup: a request for TLS is refused (the client then goes on in plain text); the startup message is accepted
    loop {
        let mut length = [0_u8; 4];
        stream.read_exact(&mut length)?;
        let mut body = vec![0_u8; u32::from_be_bytes(length) as usize - 4];
        stream.read_exact(&mut body)?;
        if body[..4] == 80_877_103_u32.to_be_bytes() {
            stream.write_all(b"N")?;
            continue;
        }
        break;
    }
    let mut hello = message(b'R', &0_i32.to_be_bytes());
    for (name, value) in [
        ("server_version", "16.0"),
        ("client_encoding", "UTF8"),
        ("server_encoding", "UTF8"),
        ("standard_conforming_strings", "on"),
        ("integer_datetimes", "on"),
        ("DateStyle", "ISO, MDY"),
        ("TimeZone", "UTC"),
    ] {
        hello.extend(message(b'S', format!("{name}\0{value}\0").as_bytes()));
    }
    hello.extend(message(b'K', &[0, 0, 0, 1, 0, 0, 0, 2]));
    hello.extend(message(b'Z', b"I"));
    stream.write_all(&hello)?;

    let mut statements: HashMap<String, Statement> = HashMap::new();
    let mut portal: Option<(String, Vec<Option<Vec<u8>>>)> = None;
    let mut failed = false; // after an error, everything up to the next Sync is skipped
    loop {
        let (kind, body) = read_message(&mut stream)?;
        if kind == b'X' {
            return Ok(());
        }
        if kind == b'S' {
            failed = false;
            stream.write_all(&message(b'Z', b"I"))?;
            continue;
        }
        if failed || kind == b'H' {
            continue;
        }
        match kind {
            b'P' => {
                let (name, rest) = cstr(&body);
                let (sql, rest) = cstr(rest);
                let (count, mut rest) = int16(rest);
                let mut types = Vec::new();
                for _ in 0..count {
                    let (oid, after) = int32(rest);
                    types.push(oid as u32);
                    rest = after;
                }
                if state.lock().expect("state").replies.contains_key(&sql) {
                    statements.insert(name, Statement { sql, types });
                    stream.write_all(&message(b'1', &[]))?;
                } else {
                    failed = true;
                    stream.write_all(&error(
                        "42601",
                        &format!(
                            "syntax error at or near \"{}\"",
                            sql.split(' ').next().unwrap_or("")
                        ),
                    ))?;
                }
            }
            b'D' => {
                let (target, rest) = (body[0], &body[1..]);
                let (name, _) = cstr(rest);
                let statement = if target == b'S' {
                    statements.get(&name)
                } else {
                    None
                };
                let sql = match (&statement, &portal) {
                    (Some(statement), _) => statement.sql.clone(),
                    (None, Some((statement, _))) => statements[statement].sql.clone(),
                    (None, None) => String::new(),
                };
                let reply = state.lock().expect("state").replies.get(&sql).cloned();
                let mut out = Vec::new();
                if let Some(statement) = statement {
                    let mut types = (statement.types.len() as u16).to_be_bytes().to_vec();
                    for oid in &statement.types {
                        types.extend_from_slice(&oid.to_be_bytes());
                    }
                    out.extend(message(b't', &types));
                }
                match reply {
                    Some(Reply::Rows { columns, .. }) if !columns.is_empty() => {
                        out.extend(row_description(&columns));
                    }
                    _ => out.extend(message(b'n', &[])),
                }
                stream.write_all(&out)?;
            }
            b'B' => {
                let (_portal, rest) = cstr(&body);
                let (statement, rest) = cstr(rest);
                let (formats, mut rest) = int16(rest);
                rest = &rest[formats * 2..];
                let (count, mut rest) = int16(rest);
                let mut values = Vec::new();
                for _ in 0..count {
                    let (length, after) = int32(rest);
                    if length < 0 {
                        values.push(None);
                        rest = after;
                    } else {
                        values.push(Some(after[..length as usize].to_vec()));
                        rest = &after[length as usize..];
                    }
                }
                let sent = &statements[&statement];
                state.lock().expect("state").seen.push(Seen {
                    sql: sent.sql.clone(),
                    types: sent.types.clone(),
                    values: values.clone(),
                });
                portal = Some((statement, values));
                stream.write_all(&message(b'2', &[]))?;
            }
            b'E' => {
                let (statement, _) = portal.take().expect("Bind came before Execute");
                let sql = statements[&statement].sql.clone();
                let reply = state.lock().expect("state").replies[&sql].clone();
                match reply {
                    Reply::Rows { rows, tag, .. } => {
                        let mut out = Vec::new();
                        for row in &rows {
                            out.extend(data_row(row));
                        }
                        out.extend(message(b'C', format!("{tag}\0").as_bytes()));
                        stream.write_all(&out)?;
                    }
                    Reply::Error { code, message } => {
                        failed = true;
                        stream.write_all(&error(&code, &message))?;
                    }
                    Reply::Hangup => return Ok(()),
                }
            }
            b'C' => {
                if body[0] == b'S' {
                    statements.remove(&cstr(&body[1..]).0);
                }
                stream.write_all(&message(b'3', &[]))?;
            }
            _ => {
                failed = true;
                stream.write_all(&error(
                    "0A000",
                    "the fixture speaks the extended protocol only",
                ))?;
            }
        }
    }
}
