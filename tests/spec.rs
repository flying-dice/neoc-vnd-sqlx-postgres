//! The executable spec: the Gherkin features in `features/`, plus the standard ones neoc-module-spec ships (require,
//! types, performance), run against the built module as a black box by the neoc module kit (`neoc-kit spec`).
//!
//! The stories need a PostgreSQL server, and the spec has none to lean on (CI has no service, a developer's machine
//! may have none): so each scenario that connects starts the loopback server of `tests/support/pgwire.rs` (127.0.0.1,
//! a free port, the wire protocol, the statements the scenario registers) or uses a loopback port nothing listens on.
//! Nothing here reaches the network. The same operations against a real PostgreSQL are the unit test
//! `against_a_server` (README, "Develop").

#[path = "support/pgwire.rs"]
mod pgwire;

use std::process::Output;

use cucumber::gherkin::Step;
use cucumber::{given, then, when};
use neoc_module_spec::{Spec, run_script};
use pgwire::{Reply, Server, closed_port, encode, oid, raw_port, type_name};

/// What a scenario has so far: its server and the script it ran.
#[derive(Default)]
struct Scenario {
    server: Option<Server>,
    script: Option<Output>,
}

impl Scenario {
    fn server(&mut self) -> &Server {
        self.server
            .as_ref()
            .expect("a Given step started the server")
    }
}

// ---------------------------------------------------------------- the server

#[given(regex = r"^a PostgreSQL server$")]
fn a_server(world: &mut Spec) {
    world.state::<Scenario>().server = Some(Server::start());
}

#[given(regex = r#"^the server answers "([^"]+)" with the command "([^"]+)"$"#)]
fn answers_command(world: &mut Spec, sql: String, tag: String) {
    world
        .state::<Scenario>()
        .server()
        .answer(&sql, Reply::command(&tag));
}

/// The table's header cells are `name:type` (a `pg_type` name: int4, text, bytea ...), each row's cells the values:
/// `NULL` for NULL, `\x` and hex for bytes, anything else the value's spelling.
#[given(regex = r#"^the server answers "([^"]+)" with rows:$"#)]
fn answers_rows(world: &mut Spec, step: &Step, sql: String) {
    let table = step.table.as_ref().expect("the step has a table");
    let columns: Vec<(String, String)> = table.rows[0]
        .iter()
        .map(|cell| {
            let (name, kind) = cell.split_once(':').expect("a header cell is name:type");
            (name.to_owned(), kind.to_owned())
        })
        .collect();
    let rows = table.rows[1..]
        .iter()
        .map(|row| {
            row.iter()
                .zip(&columns)
                .map(|(text, (_, kind))| encode(kind, text))
                .collect()
        })
        .collect::<Vec<_>>();
    let reply = Reply::Rows {
        tag: format!("SELECT {}", rows.len()),
        columns: columns
            .iter()
            .map(|(name, kind)| (name.clone(), oid(kind)))
            .collect(),
        rows,
    };
    world.state::<Scenario>().server().answer(&sql, reply);
}

#[given(regex = r#"^the server answers "([^"]+)" with the error (\w+) "([^"]+)"$"#)]
fn answers_error(world: &mut Spec, sql: String, code: String, message: String) {
    world
        .state::<Scenario>()
        .server()
        .answer(&sql, Reply::Error { code, message });
}

#[given(regex = r#"^the server answers "([^"]+)" by hanging up$"#)]
fn answers_hangup(world: &mut Spec, sql: String) {
    world
        .state::<Scenario>()
        .server()
        .answer(&sql, Reply::Hangup);
}

#[then(regex = r#"^the server was sent "([^"]+)" with the parameter types (.+)$"#)]
fn was_sent(world: &mut Spec, sql: String, types: String) {
    let wanted: Vec<&str> = types.split(", ").collect();
    let seen = world.state::<Scenario>().server().seen();
    let sent = seen
        .iter()
        .find(|seen| seen.sql == sql)
        .unwrap_or_else(|| panic!("the server was never sent {sql:?}: {seen:?}"));
    let got: Vec<String> = sent.types.iter().map(|oid| type_name(*oid)).collect();
    assert_eq!(got, wanted, "the parameter types of {sql:?}");
}

#[then(regex = r#"^the server was sent "([^"]+)" with no parameters$"#)]
fn was_sent_bare(world: &mut Spec, sql: String) {
    let seen = world.state::<Scenario>().server().seen();
    let sent = seen
        .iter()
        .find(|seen| seen.sql == sql)
        .unwrap_or_else(|| panic!("the server was never sent {sql:?}: {seen:?}"));
    assert!(sent.types.is_empty() && sent.values.is_empty(), "{sent:?}");
}

#[then(regex = r#"^the server was sent "([^"]+)" with the parameter bytes (.+)$"#)]
fn was_sent_bytes(world: &mut Spec, sql: String, bytes: String) {
    let wanted: Vec<Option<Vec<u8>>> = bytes
        .split(", ")
        .map(|cell| encode("text", cell.trim_matches('\'')))
        .collect();
    let seen = world.state::<Scenario>().server().seen();
    let sent = seen
        .iter()
        .find(|seen| seen.sql == sql)
        .unwrap_or_else(|| panic!("the server was never sent {sql:?}: {seen:?}"));
    assert_eq!(sent.values, wanted, "the parameter bytes of {sql:?}");
}

// ---------------------------------------------------------------- scripts

/// Runs `code` with `sqlx_postgres` bound to the module and `{url}`, `{closed}` and `{garbage}` replaced: the
/// scenario's server (a PostgreSQL URL), a loopback port nothing listens on, and one whose server answers anything
/// with bytes that are not the protocol.
fn run(world: &mut Spec, code: &str) {
    let scenario = world.state::<Scenario>();
    let url = scenario
        .server
        .as_ref()
        .map(Server::url)
        .unwrap_or_default();
    let code = code
        .replace("{url}", &url)
        .replace("{closed}", &closed_port().to_string())
        .replace(
            "{garbage}",
            &raw_port(Some(b"this is not PostgreSQL")).to_string(),
        );
    let script = format!("local sqlx_postgres = require(\"sqlx_postgres\")\n{code}\n");
    scenario.script = Some(run_script(&script));
}

#[when(regex = r"^I run: (.+)$")]
fn run_line(world: &mut Spec, code: String) {
    run(world, &code);
}

#[when(regex = r"^I run:$")]
fn run_block(world: &mut Spec, step: &Step) {
    let code = step.docstring.clone().expect("the step has a docstring");
    run(world, &code);
}

#[then(regex = r"^the script succeeds$")]
fn succeeds(world: &mut Spec) {
    let output = world
        .state::<Scenario>()
        .script
        .take()
        .expect("a When step ran a script");
    assert!(
        output.status.success(),
        "the script failed ({}):\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn main() {
    neoc_module_spec::run(env!("CARGO_MANIFEST_DIR"));
}
