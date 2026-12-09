//! Unit benches: instructions per call of the module's own functions, counted by callgrind (gungraun), with Luau
//! embedded. Deterministic, so a change of 1% shows. The neoc module kit runs them (`kit units`, and
//! `-- --save-baseline=NAME` / `-- --baseline=NAME` to compare).
//!
//! The calls are whole round trips to a loopback server of this process (`tests/support/pgwire.rs`, on a thread of
//! its own, answering the statements of bench/workloads.lua with the rows it describes): what is counted is the
//! module's work in the call (reading the arguments, binding, blocking on the runtime, reading every row into Lua
//! tables) together with sqlx's and the fixture's, one call after a warm-up call that started the module's runtime and
//! opened the pooled connection, so what is counted is the steady state of a script that makes the call again. The
//! refusals (`refuse_*`) go through the module's own code only, before anything is sent.
//!
//! Each bench builds its Lua state, server and input in a setup that is not counted, and returns the state, so that
//! dropping it is not counted either.

#[path = "../tests/support/pgwire.rs"]
mod pgwire;

use std::hint::black_box;

use gungraun::prelude::*;
use neoc_module::mlua::prelude::*;
use pgwire::{Reply, Server, encode, oid};

/// A Lua state with bench/workloads.lua evaluated in it.
fn workloads() -> (Lua, LuaTable) {
    let lua = Lua::new();
    let workloads = lua
        .load(include_str!("../bench/workloads.lua"))
        .eval()
        .expect("workloads.lua runs");
    (lua, workloads)
}

/// One of bench/workloads.lua's sizes, by name.
fn size(name: &str) -> usize {
    let (_lua, workloads) = workloads();
    workloads
        .get::<LuaTable>("sizes")
        .unwrap()
        .get(name)
        .unwrap()
}

/// One of bench/workloads.lua's statements, by name.
fn sql(name: &str) -> String {
    let (_lua, workloads) = workloads();
    workloads.get::<LuaTable>("sql").unwrap().get(name).unwrap()
}

/// Rows 1 to `n` of bench/workloads.lua's `row`, in the binary format of each column.
fn rows(n: usize) -> Vec<Vec<Option<Vec<u8>>>> {
    (1..=n)
        .map(|i| {
            vec![
                encode("int8", &i.to_string()),
                encode("text", &format!("user-{i}")),
                encode("float8", &(i as f64 / 2.0).to_string()),
                encode("bool", if i % 2 == 0 { "true" } else { "false" }),
                Some(vec![(i % 256) as u8; 16]),
            ]
        })
        .collect()
}

/// A server that answers workloads.lua's statements, and a Lua state with the module opened on it and used once (the
/// warm-up: it starts the module's runtime and makes the pooled connection and the prepared statement).
fn connected(statement: &'static str) -> (Lua, LuaAnyUserData, String) {
    let server = Server::start();
    let columns: Vec<(String, u32)> = [
        ("id", "int8"),
        ("name", "text"),
        ("score", "float8"),
        ("active", "bool"),
        ("blob", "bytea"),
    ]
    .iter()
    .map(|(name, kind)| ((*name).to_owned(), oid(kind)))
    .collect();
    server.answer(&sql("insert"), Reply::command("INSERT 0 1"));
    for name in ["small", "large"] {
        let n = size(name);
        server.answer(
            &sql(name),
            Reply::Rows {
                columns: columns.clone(),
                rows: rows(n),
                tag: format!("SELECT {n}"),
            },
        );
    }
    let lua = neoc_module::testing::lua();
    let exports = sqlx_postgres::sqlx_postgres(&lua).unwrap();
    let open: LuaFunction = exports.get("open").unwrap();
    let db: LuaAnyUserData = open.call(server.url()).unwrap();
    let statement = sql(statement);
    match statement.as_str() {
        s if s == sql("insert") => {
            let _: u64 = db.call_method("execute", (s, 1, "alice")).unwrap();
        }
        s => {
            let _: LuaTable = db.call_method("query", s).unwrap();
        }
    }
    (lua, db, statement)
}

fn insert(_: ()) -> (Lua, LuaAnyUserData, String) {
    connected("insert")
}

fn small(_: ()) -> (Lua, LuaAnyUserData, String) {
    connected("small")
}

fn large(_: ()) -> (Lua, LuaAnyUserData, String) {
    connected("large")
}

// execute: one INSERT with two parameters, one round trip.
#[library_benchmark]
#[bench::insert(args = (()), setup = insert)]
fn execute((lua, db, sql): (Lua, LuaAnyUserData, String)) -> (Lua, LuaAnyUserData, u64) {
    let affected: u64 = black_box(&db)
        .call_method("execute", (black_box(sql.as_str()), 1, "alice"))
        .unwrap();
    (lua, db, affected)
}

// query: every row of a SELECT into Lua tables, ten rows and a thousand.
#[library_benchmark]
#[bench::small(args = (()), setup = small)]
#[bench::large(args = (()), setup = large)]
fn query((lua, db, sql): (Lua, LuaAnyUserData, String)) -> (Lua, LuaAnyUserData, LuaTable) {
    let rows: LuaTable = black_box(&db)
        .call_method("query", black_box(sql.as_str()))
        .unwrap();
    (lua, db, rows)
}

// query_one: the first row of a SELECT of ten.
#[library_benchmark]
#[bench::small(args = (()), setup = small)]
fn query_one((lua, db, sql): (Lua, LuaAnyUserData, String)) -> (Lua, LuaAnyUserData, LuaTable) {
    let row: LuaTable = black_box(&db)
        .call_method("query_one", black_box(sql.as_str()))
        .unwrap();
    (lua, db, row)
}

/// A Lua state and the module's table in it.
fn module(_: ()) -> (Lua, LuaTable) {
    let lua = neoc_module::testing::lua();
    let exports = sqlx_postgres::sqlx_postgres(&lua).unwrap();
    (lua, exports)
}

// refuse_url: a URL that is not one, refused before anything is opened: the argument read, the URL parsed, the typed
// error built for the script.
#[library_benchmark]
#[bench::invalid(args = (()), setup = module)]
fn refuse_url((lua, exports): (Lua, LuaTable)) -> (Lua, LuaTable, LuaValue) {
    let open: LuaFunction = exports.get("open").unwrap();
    let (db, err): (LuaValue, LuaValue) = black_box(&open).call(black_box("not-a-url")).unwrap();
    assert!(db.is_nil() && !err.is_nil());
    (lua, exports, err)
}

library_benchmark_group!(
    name = units,
    benchmarks = [execute, query, query_one, refuse_url]
);
main!(library_benchmark_groups = units);
