//! Unit tests of the module (`cargo test --lib --no-default-features`, Luau embedded): its helpers, the way sqlx's
//! errors become typed ones, and every call against the loopback PostgreSQL fixture of `tests/support/pgwire.rs`. They
//! live beside the code, not in it, so that coverage measures the module, not its tests. The legacy crate's own tests
//! are here too: the text family, the malformed URL and the argument refusal; its script for a real server is
//! `features/server.feature`. `neoc_module::module!` adds the declarations and doc-example tests.

#[path = "../tests/support/pgwire.rs"]
mod pgwire;

use neoc_module::mlua::prelude::*;
use pgwire::{Reply, Server, closed_port, encode, oid, raw_port};

use crate::api::{Error, Violation};
use crate::is_text_type;

/// A Luau state with the module as the global `sqlx_postgres`.
fn lua() -> Lua {
    let lua = neoc_module::testing::lua();
    lua.globals()
        .set("sqlx_postgres", crate::sqlx_postgres(&lua).unwrap())
        .unwrap();
    lua
}

/// `script` run with `URL` the fixture `server`'s.
fn run(server: &Server, script: &str) {
    let lua = lua();
    lua.globals().set("URL", server.url()).unwrap();
    lua.load(script).exec().unwrap();
}

fn rows(columns: &[(&str, &str)], rows: &[&[&str]]) -> Reply {
    Reply::Rows {
        columns: columns
            .iter()
            .map(|(name, kind)| ((*name).to_owned(), oid(kind)))
            .collect(),
        rows: rows
            .iter()
            .map(|row| {
                row.iter()
                    .zip(columns)
                    .map(|(text, (_, kind))| encode(kind, text))
                    .collect()
            })
            .collect(),
        tag: format!("SELECT {}", rows.len()),
    }
}

// ---------------------------------------------------------------- the legacy crate's tests

#[test]
fn text_family_decodes_as_string() {
    for t in ["TEXT", "VARCHAR", "CHAR", "NAME", "UNKNOWN", "citext"] {
        assert!(is_text_type(t), "{t}");
    }
}

#[test]
fn other_types_are_rejected() {
    for t in [
        "NUMERIC",
        "TIMESTAMPTZ",
        "INTERVAL",
        "INT4[]",
        "MONEY",
        "JSON",
        "JSONB",
        "UUID",
    ] {
        assert!(!is_text_type(t), "{t}");
    }
}

#[test]
fn a_malformed_url_is_a_typed_error() {
    let lua = lua();
    let (kind, op, text): (String, String, String) = lua
        .load(
            r#"
            local db, err = sqlx_postgres.open("not-a-url")
            assert(db == nil)
            return err.kind, err.op, tostring(err)
            "#,
        )
        .eval()
        .unwrap();
    assert_eq!(kind, "invalid_url");
    assert_eq!(op, "sqlx_postgres.open");
    assert!(
        text.starts_with("sqlx_postgres.open: invalid_url: "),
        "{text}"
    );
}

#[test]
fn a_url_that_is_not_a_string_is_refused_as_an_argument() {
    let lua = lua();
    let text: String = lua
        .load(
            r#"
            local ok, refused = pcall(sqlx_postgres.open, 5)
            assert(not ok)
            return tostring(refused)
            "#,
        )
        .eval()
        .unwrap();
    assert!(
        text.contains("sqlx_postgres.open: argument #1 'url'"),
        "{text}"
    );
}

// ---------------------------------------------------------------- errors

#[test]
fn what_sqlx_reports_is_a_typed_error() {
    assert!(matches!(
        Error::from(sqlx::Error::PoolClosed),
        Error::Closed
    ));
    assert!(matches!(
        Error::from(sqlx::Error::PoolTimedOut),
        Error::PoolTimedOut
    ));
    let io = sqlx::Error::Io(std::io::Error::other("reset"));
    assert!(matches!(Error::from(io), Error::Connection { reason } if reason.contains("reset")));
    assert!(matches!(
        Error::from(sqlx::Error::Protocol("bad".into())),
        Error::Connection { .. }
    ));
    assert!(matches!(
        Error::from(sqlx::Error::Tls("no".into())),
        Error::Connection { .. }
    ));
    assert!(matches!(
        Error::from(sqlx::Error::RowNotFound),
        Error::Other { .. }
    ));
}

#[test]
fn a_violation_is_named_by_its_constraint() {
    let server = Server::start();
    for (code, violation) in [
        ("23505", "unique"),
        ("23503", "foreign_key"),
        ("23502", "not_null"),
        ("23514", "check"),
        ("23P01", "exclusion"),
    ] {
        let sql = format!("INSERT violating {code}");
        server.answer(
            &sql,
            Reply::Error {
                code: code.into(),
                message: format!("violates {violation}"),
            },
        );
        let lua = lua();
        lua.globals().set("URL", server.url()).unwrap();
        lua.globals().set("SQL", sql).unwrap();
        lua.globals().set("CODE", code).unwrap();
        lua.globals().set("VIOLATION", violation).unwrap();
        lua.load(
            r#"
            local db = assert(sqlx_postgres.open(URL))
            local n, err = db:execute(SQL)
            assert(n == nil and err.kind == "constraint", err.kind)
            assert(err.violation == VIOLATION and err.code == CODE)
            assert(err.op == "sqlx_postgres.Database:execute")
            "#,
        )
        .exec()
        .unwrap();
    }
    assert_eq!(
        serde_json::to_string(&Violation::ForeignKey).unwrap(),
        "\"foreign_key\""
    );
}

#[test]
fn a_statement_the_server_refuses_is_a_database_error_with_its_code() {
    let server = Server::start();
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        local n, err = db:execute("NOT VALID SQL")
        assert(n == nil and err.kind == "database" and err.code == "42601")
        assert(err.op == "sqlx_postgres.Database:execute")
        local rows, qerr = db:query("NOT VALID SQL")
        assert(rows == nil and qerr.kind == "database" and qerr.op == "sqlx_postgres.Database:query")
        local one, oerr = db:query_one("NOT VALID SQL")
        assert(one == nil and oerr.kind == "database" and oerr.op == "sqlx_postgres.Database:query_one")
        "#,
    );
}

#[test]
fn a_connection_that_breaks_is_a_connection_error() {
    let server = Server::start();
    server.answer("SELECT hangup", Reply::Hangup);
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        local rows, err = db:query("SELECT hangup")
        assert(rows == nil and err.kind == "connection", err and err.kind)
        "#,
    );
}

#[test]
fn nothing_listening_is_a_connect_error() {
    let lua = lua();
    lua.globals()
        .set(
            "URL",
            format!("postgres://fixture@127.0.0.1:{}/fixture", closed_port()),
        )
        .unwrap();
    lua.load(
        r#"
        local db, err = sqlx_postgres.open(URL)
        assert(db == nil and err.kind == "connect" and err.op == "sqlx_postgres.open")
        assert(#err.reason > 0 and err.message == err.reason)
        "#,
    )
    .exec()
    .unwrap();
}

#[test]
fn a_server_that_does_not_speak_postgres_is_a_connect_error() {
    let lua = lua();
    let port = raw_port(Some(b"this is not postgres"));
    lua.globals()
        .set(
            "URL",
            format!("postgres://fixture@127.0.0.1:{port}/fixture"),
        )
        .unwrap();
    lua.load(
        r#"
        local db, err = sqlx_postgres.open(URL)
        assert(db == nil and err.kind == "connect")
        "#,
    )
    .exec()
    .unwrap();
}

// ---------------------------------------------------------------- calls

#[test]
fn execute_says_how_many_rows_it_changed() {
    let server = Server::start();
    server.answer("CREATE TABLE t (id INT)", Reply::command("CREATE TABLE"));
    server.answer(
        "INSERT INTO t (id, v) VALUES ($1, $2)",
        Reply::command("INSERT 0 1"),
    );
    server.answer("UPDATE t SET v = $1", Reply::command("UPDATE 2"));
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        assert(db:execute("CREATE TABLE t (id INT)") == 0)
        assert(db:execute("INSERT INTO t (id, v) VALUES ($1, $2)", 1, "alice") == 1)
        assert(db:execute("UPDATE t SET v = $1", "x") == 2)
        "#,
    );
}

#[test]
fn a_parameter_binds_as_its_lua_type_says() {
    let server = Server::start();
    server.answer("INSERT params", Reply::command("INSERT 0 1"));
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        assert(db:execute("INSERT params", true, 7, 2 ^ 40, 2.5, "text", "\255\0", nil) == 1)
        "#,
    );
    let seen = server.seen();
    assert_eq!(seen.len(), 1);
    let types: Vec<String> = seen[0]
        .types
        .iter()
        .map(|t| pgwire::type_name(*t))
        .collect();
    assert_eq!(
        types,
        ["bool", "int8", "int8", "float8", "text", "bytea", "int8"]
    );
    assert_eq!(
        seen[0].values,
        [
            Some(vec![1]),
            Some(7_i64.to_be_bytes().to_vec()),
            Some((1_i64 << 40).to_be_bytes().to_vec()),
            Some(2.5_f64.to_be_bytes().to_vec()),
            Some(b"text".to_vec()),
            Some(vec![0xff, 0]),
            None,
        ]
    );
}

#[test]
fn a_number_past_what_int8_holds_binds_as_float8() {
    let server = Server::start();
    server.answer("INSERT big", Reply::command("INSERT 0 1"));
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        assert(db:execute("INSERT big", 2 ^ 63, -(2 ^ 63), 1 / 0) == 1)
        "#,
    );
    let types: Vec<String> = server.seen()[0]
        .types
        .iter()
        .map(|t| pgwire::type_name(*t))
        .collect();
    assert_eq!(types, ["float8", "int8", "float8"]);
}

#[test]
fn a_row_is_a_table_from_column_name_to_value() {
    let server = Server::start();
    server.answer(
        "SELECT every kind",
        rows(
            &[
                ("f", "bool"),
                ("s", "int2"),
                ("i", "int4"),
                ("big", "int8"),
                ("r", "float4"),
                ("x", "float8"),
                ("b", "bytea"),
                ("t", "text"),
                ("v", "varchar"),
                ("c", "bpchar"),
                ("n", "name"),
                ("missing", "text"),
            ],
            &[&[
                "true",
                "-7",
                "100000",
                "1099511627776",
                "0.5",
                "3.14",
                "\\x00010203fe",
                "héllo",
                "varying",
                "abc",
                "pg_class",
                "NULL",
            ]],
        ),
    );
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        local row = assert(db:query_one("SELECT every kind"))
        assert(row.f == true and row.s == -7 and row.i == 100000 and row.big == 2 ^ 40)
        assert(row.r == 0.5 and row.x == 3.14 and row.b == "\0\1\2\3\254")
        assert(row.t == "héllo" and row.v == "varying" and row.c == "abc" and row.n == "pg_class")
        assert(row.missing == nil)
        local all = assert(db:query("SELECT every kind"))
        assert(#all == 1 and all[1].big == 2 ^ 40)
        "#,
    );
}

#[test]
fn query_returns_every_row_in_order_and_query_one_the_first() {
    let server = Server::start();
    server.answer(
        "SELECT id, v FROM t",
        rows(
            &[("id", "int4"), ("v", "text")],
            &[&["1", "alice"], &["2", "x"], &["3", "b"]],
        ),
    );
    server.answer("SELECT none", rows(&[("id", "int4")], &[]));
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        local all = assert(db:query("SELECT id, v FROM t"))
        assert(#all == 3 and all[1].v == "alice" and all[2].id == 2 and all[3].v == "b")
        local first = assert(db:query_one("SELECT id, v FROM t"))
        assert(first.id == 1)
        assert(#assert(db:query("SELECT none")) == 0)
        local none, err = db:query_one("SELECT none")
        assert(none == nil and err == nil)
        "#,
    );
}

#[test]
fn a_column_with_no_lua_form_is_unsupported_and_says_how_to_cast() {
    let server = Server::start();
    server.answer(
        "SELECT 1::numeric AS n",
        rows(&[("n", "numeric")], &[&["1"]]),
    );
    server.answer(
        "SELECT '{}'::jsonb AS j",
        rows(&[("j", "jsonb")], &[&["{}"]]),
    );
    server.answer(
        "SELECT 1::numeric::text AS n",
        rows(&[("n", "text")], &[&["1"]]),
    );
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        for _, case in ipairs({ { "SELECT 1::numeric AS n", "n", "NUMERIC" }, { "SELECT '{}'::jsonb AS j", "j", "JSONB" } }) do
            local row, err = db:query_one(case[1])
            assert(row == nil and err.kind == "unsupported_column")
            assert(err.column == case[2] and err.type_name == case[3])
            assert(string.find(err.message, "cast to text in SQL", 1, true))
            local all, all_err = db:query(case[1])
            assert(all == nil and all_err.kind == "unsupported_column")
        end
        assert(assert(db:query_one("SELECT 1::numeric::text AS n")).n == "1")
        "#,
    );
}

#[test]
fn a_value_that_is_not_what_its_type_says_is_a_decode_error() {
    let server = Server::start();
    // text that is not UTF-8, in a column that says it is text
    server.answer(
        "SELECT broken text",
        rows(&[("n", "int4"), ("t", "text")], &[&["1", "\\xff"]]),
    );
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        local text, err = db:query("SELECT broken text")
        assert(text == nil and err.kind == "decode" and err.column == "t", tostring(err))
        local one, one_err = db:query_one("SELECT broken text")
        assert(one == nil and one_err.kind == "decode" and one_err.column == "t")
        assert(tostring(one_err):find("sqlx_postgres.Database:query_one: decode: column t: ", 1, true), tostring(one_err))
        "#,
    );
}

#[test]
fn close_is_idempotent_and_every_later_call_fails_closed() {
    let server = Server::start();
    server.answer("SELECT 1", rows(&[("one", "int4")], &[&["1"]]));
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        assert(assert(db:query_one("SELECT 1")).one == 1)
        db:close()
        db:close()
        for name, call in {
            execute = function() return db:execute("SELECT 1") end,
            query = function() return db:query("SELECT 1") end,
            query_one = function() return db:query_one("SELECT 1") end,
        } do
            local value, err = call()
            assert(value == nil and err.kind == "closed", name)
            assert(tostring(err) == "sqlx_postgres.Database:" .. name .. ": closed: database is closed")
        end
        "#,
    );
}

#[test]
fn a_database_that_is_collected_closes_its_connections() {
    let server = Server::start();
    server.answer("SELECT 1", rows(&[("one", "int4")], &[&["1"]]));
    let lua = lua();
    lua.globals().set("URL", server.url()).unwrap();
    lua.load(
        r#"
        do
            local db = assert(sqlx_postgres.open(URL))
            assert(assert(db:query_one("SELECT 1")).one == 1)
        end
        collectgarbage()
        collectgarbage()
        "#,
    )
    .exec()
    .unwrap();
    drop(lua);
    assert!(server.connections() >= 1);
}

#[test]
fn the_same_statement_runs_again_and_again() {
    let server = Server::start();
    server.answer("SELECT 1", rows(&[("one", "int4")], &[&["1"]]));
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        for _ = 1, 5 do
            assert(assert(db:query_one("SELECT 1")).one == 1)
        end
        "#,
    );
    assert_eq!(server.seen().len(), 5);
}

#[test]
fn arguments_that_are_not_values_are_refused_naming_the_argument() {
    let server = Server::start();
    server.answer("SELECT 1", rows(&[("one", "int4")], &[&["1"]]));
    run(
        &server,
        r#"
        local db = assert(sqlx_postgres.open(URL))
        local ok, e = pcall(db.query, db, { "not", "sql" })
        assert(not ok and tostring(e):find("sqlx_postgres.Database:query: argument #1 'sql'", 1, true), tostring(e))
        local ok2, e2 = pcall(db.execute, db, "SELECT 1", {})
        assert(not ok2 and tostring(e2):find("sqlx_postgres.Database:execute", 1, true), tostring(e2))
        "#,
    );
}

// ---------------------------------------------------------------- a real server

/// The legacy crate's script for a real server, unchanged but for the module's name: every operation against a
/// PostgreSQL that is not this fixture (the fixture checks the protocol, a server checks SQL). `URL` is the server.
const SERVER_SCRIPT: &str = r#"
        -- `sqlx_postgres` is the module (a global of the test) and `URL` the server

        -- open
        local db, open_err = sqlx_postgres.open(URL)
        assert(open_err == nil and db ~= nil)

        -- execute: rows affected
        db:execute("DROP TABLE IF EXISTS exec_t")
        local n, err = db:execute("CREATE TABLE exec_t (id INT PRIMARY KEY, v TEXT)")
        assert(err == nil and n == 0)
        n, err = db:execute("INSERT INTO exec_t (id, v) VALUES ($1, $2)", 1, "alice")
        assert(err == nil and n == 1)
        assert(db:execute("INSERT INTO exec_t VALUES (2, 'a'), (3, 'b'), (4, 'a')") == 3)
        assert(db:execute("UPDATE exec_t SET v = $1 WHERE v = $2", "x", "a") == 2)

        -- invalid SQL
        local bad, bad_err = db:execute("NOT VALID SQL")
        assert(bad == nil and bad_err.kind == "database" and bad_err.op == "sqlx_postgres.Database:execute")
        assert(bad_err.code == "42601")

        -- a constraint
        local dup, dup_err = db:execute("INSERT INTO exec_t (id, v) VALUES ($1, $2)", 1, "again")
        assert(dup == nil and dup_err.kind == "constraint" and dup_err.violation == "unique" and dup_err.code == "23505")

        -- nil binds as NULL (an INT8 on Postgres: the column must be a number), the last value too
        db:execute("DROP TABLE IF EXISTS exec_null")
        db:execute("CREATE TABLE exec_null (id INT PRIMARY KEY, v BIGINT)")
        assert(db:execute("INSERT INTO exec_null (id, v) VALUES ($1, $2)", 1, nil) == 1)
        assert(db:execute("INSERT INTO exec_null (v, id) VALUES ($1, $2)", nil, 2) == 1)
        local null_rows = assert(db:query("SELECT id, v FROM exec_null ORDER BY id"))
        assert(#null_rows == 2 and null_rows[1].id == 1 and null_rows[1].v == nil)
        assert(null_rows[2].id == 2 and null_rows[2].v == nil)
        -- fewer values than placeholders: the server refuses the statement
        local short, short_err = db:execute("INSERT INTO exec_null (id, v) VALUES ($1, $2)", 3)
        assert(short == nil and short_err.kind == "database")
        -- more values than placeholders: Postgres takes a parameter a statement does not use, so the statement runs
        -- and the values past its last placeholder are not used
        assert(db:execute("INSERT INTO exec_null (id) VALUES ($1)", 3, nil) == 1)
        assert(db:execute("DELETE FROM exec_null WHERE id = $1", 3, "unused") == 1)

        -- query
        local rows, query_err = db:query("SELECT id, v FROM exec_t ORDER BY id")
        assert(query_err == nil and #rows == 4)
        assert(rows[1].id == 1 and rows[1].v == "alice")
        assert(rows[2].id == 2 and rows[2].v == "x")
        assert(#assert(db:query("SELECT * FROM exec_t WHERE id > 99")) == 0)
        local where = assert(db:query("SELECT v FROM exec_t WHERE v = $1", "b"))
        assert(#where == 1 and where[1].v == "b")

        -- the types of values
        db:execute("DROP TABLE IF EXISTS q_types")
        db:execute("CREATE TABLE q_types (id INT PRIMARY KEY, x DOUBLE PRECISION, b BYTEA, f BOOL, c CHAR(3), big BIGINT, s SMALLINT, r REAL)")
        assert(db:execute("INSERT INTO q_types VALUES (1, $1, $2, $3, 'abc', $4, 7, 0.5)", 3.14, "\0\1\2\254\255", true, 2 ^ 40) == 1)
        local typed = assert(db:query_one("SELECT x, b, f, c, big, s, r FROM q_types WHERE id = 1"))
        assert(typed.x == 3.14 and typed.b == "\0\1\2\254\255" and typed.f == true and typed.c == "abc")
        assert(typed.big == 2 ^ 40 and typed.s == 7 and typed.r == 0.5)

        -- a column type with no Lua form is an error with a cast hint; cast to text works
        for _, q in ipairs({ "SELECT 1::numeric AS n", "SELECT '{}'::jsonb AS j" }) do
            local row, unsupported = db:query_one(q)
            assert(row == nil and unsupported.kind == "unsupported_column")
            assert(unsupported.column == "n" or unsupported.column == "j")
            assert(unsupported.type_name == "NUMERIC" or unsupported.type_name == "JSONB")
            assert(string.find(unsupported.message, "cast to text in SQL", 1, true))
            local all, all_unsupported = db:query(q)
            assert(all == nil and all_unsupported.kind == "unsupported_column")
        end
        assert(assert(db:query_one("SELECT 1::numeric::text AS n")).n == "1")

        -- query_one
        local row, one_err = db:query_one("SELECT id, v FROM exec_t WHERE id = $1", 1)
        assert(one_err == nil and row.id == 1 and row.v == "alice")
        local none, none_err = db:query_one("SELECT * FROM exec_t WHERE id = $1", 999)
        assert(none == nil and none_err == nil)

        -- close: idempotent, and everything after it fails
        db:close()
        db:close()
        local closed, closed_err = db:execute("SELECT 1")
        assert(closed == nil and closed_err.kind == "closed")
        assert(tostring(closed_err) == "sqlx_postgres.Database:execute: closed: database is closed")
"#;

/// Against a real server: `NEOC_TEST_POSTGRES_URL=postgres://postgres:pw@127.0.0.1:5432/postgres cargo test --lib
/// --no-default-features against_a_server -- --ignored`. The script creates and drops its own tables (`exec_t`,
/// `exec_null`, `q_types`).
#[test]
#[ignore = "needs a PostgreSQL server: set NEOC_TEST_POSTGRES_URL"]
fn against_a_server() {
    let url = std::env::var("NEOC_TEST_POSTGRES_URL")
        .expect("NEOC_TEST_POSTGRES_URL is the server to test against");
    let lua = lua();
    lua.globals().set("URL", url).unwrap();
    lua.load(SERVER_SCRIPT).exec().unwrap();
}
