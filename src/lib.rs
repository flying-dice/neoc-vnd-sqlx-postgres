//! PostgreSQL: `require("@sqlx_postgres")`, the `sqlx` crate's pure-Rust driver as a native neoc module. It is the
//! `vnd:sqlx_postgres` module of NeoC's linked build (the `_legacy` crate in this repository's history), with the
//! same four operations, parameters, rows and typed errors.
//!
//! A connection string is a standard Postgres URL: `postgres://user:pass@host:5432/dbname`. TLS is not in this
//! build: connect to plaintext servers only.
//!
//! Postgres numbers its placeholders: `$1, $2, ...` (not `?`).
//!
//! ```lua
//! local sqlx_postgres = require("@sqlx_postgres")
//! local db = assert(sqlx_postgres.open("postgres://postgres@127.0.0.1/test"))
//! db:execute("CREATE TABLE users (id INT PRIMARY KEY, name TEXT)")
//! db:execute("INSERT INTO users (id, name) VALUES ($1, $2)", 1, "alice")
//! local rows = assert(db:query("SELECT id, name FROM users"))
//! db:close()
//! ```
//!
//! **What differs from the linked module.** A native module cannot yield, so a call **blocks the script until the
//! server has answered** (or sqlx's own limit passes: connecting and waiting for a free connection of the pool give up
//! after 30 seconds). Other coroutines of the same script do not run meanwhile. Connections are still pooled (sqlx's
//! defaults: at most 10), the pool's work running on a runtime of the module's own, and calls from one script run one
//! after another. The module is required through a `.luaurc` alias and granted by its library name
//! (`--allow sqlx_postgres`), not by the old built-in name `vnd:sqlx_postgres`.
//!
//! A native module has the process's full power, so a script that holds the grant can reach any server the machine
//! can: the module has no host allow-list of its own. Grant it to the apps that need it, and no others.
//!
//! Parameters: the arguments after the SQL are the values for the statement's placeholders, in order: the first
//! binds `$1`. Fewer values than placeholders is the server's `database` error; a value past the last placeholder
//! is not used (Postgres takes a parameter a statement does not use). A boolean binds as `BOOL`, a whole number as `INT8`, any other number as `FLOAT8`, a string as
//! `TEXT` when it is UTF-8 and as `BYTEA` otherwise. A `nil` binds `NULL`, the last one too, as an `INT8`:
//! Postgres types its parameters, and refuses that `NULL` for a `TEXT` column, so for anything but a number
//! prefer `NULL` written in the SQL. Casts work as usual: `INSERT ... VALUES ($1::int)`.
//!
//! Rows: a row is a table from column name to value. `BOOL` is a boolean, `INT2` / `INT4` / `INT8` and `FLOAT4` /
//! `FLOAT8` are numbers, `BYTEA` is a string byte for byte, and `TEXT` / `VARCHAR` / `CHAR(n)` / `NAME` / `citext`
//! are strings. `NULL` is `nil` (the key is absent). A column of any other type is the error
//! `unsupported_column`: cast it to text in the SQL (`SELECT created_at::text`, `SELECT data::text` for `JSON` /
//! `JSONB`, `SELECT id::text` for `UUID`).
//!
//! The API's rules:
//! - A parameter that is not a boolean, a number or a string (and SQL that is not a string) is refused as an argument.
//! - A failure is a typed error: `OpenError` (`invalid_url`, `connect`) and `Error` (`closed`, `constraint`,
//!   `database`, `connection`, `pool_timed_out`, `unsupported_column`, `decode`, `other`).
//! - A column of an unsupported type, and a value that does not decode, are returned errors (`unsupported_column` with
//!   the column and its type, `decode`).

// What mlua-ir's macros imply, for the module below: a script's value is read before the call, so a function
// takes it owned (`needless_pass_by_value`); a module is named after what it exposes (`module_inception`).
#![allow(clippy::needless_pass_by_value, clippy::module_inception)]

use neoc_module::mlua_ir;

mod runtime;

/// Column types that decode as a Lua string: the TEXT family (`CHAR(n)` reports as `CHAR`), `UNKNOWN` and
/// `citext`. These are the types sqlx lets `String` decode. Every other type without a number, boolean or bytes
/// form (NUMERIC, JSON, JSONB, UUID, dates and times, arrays) is `unsupported_column`; callers cast to text in SQL.
fn is_text_type(type_name: &str) -> bool {
    matches!(
        type_name,
        "TEXT" | "VARCHAR" | "CHAR" | "NAME" | "UNKNOWN" | "citext"
    )
}

/// PostgreSQL for neoc, over the sqlx crate.
#[mlua_ir::module("sqlx_postgres")]
mod api {
    use std::collections::HashMap;
    use std::str::FromStr;

    use super::mlua_ir;
    use mlua_ir::{Bytes, LuaError, Object, OneOf, Shape, Variadic};
    use serde::{Deserialize, Serialize};
    use sqlx::error::ErrorKind;
    use sqlx::pool::PoolOptions;
    use sqlx::postgres::{PgArguments, PgConnectOptions, PgPool, PgRow, Postgres};
    use sqlx::query::Query;
    use sqlx::{AssertSqlSafe, Column, Row as _, TypeInfo, ValueRef};
    use tokio::runtime::Runtime;

    use super::is_text_type;
    use crate::runtime::runtime;

    /// 2^63: the first whole number past what an INT8 holds.
    const INT8_END: f64 = 9_223_372_036_854_775_808.0;

    /// A value bound to a `$n` placeholder. A whole number binds as `INT8`, any other number as `FLOAT8`, a
    /// string as `TEXT` when it is UTF-8 and as `BYTEA` otherwise.
    #[derive(Debug, Clone, OneOf)]
    pub enum Param {
        /// `BOOL`.
        Boolean(bool),
        /// `INT8` when whole, `FLOAT8` otherwise.
        Number(f64),
        /// `TEXT` when UTF-8, `BYTEA` otherwise.
        Text(Bytes),
    }

    /// A value of a row.
    #[derive(Debug, Clone, OneOf)]
    pub enum Cell {
        /// A `BOOL` column.
        Boolean(bool),
        /// An `INT2`, `INT4`, `INT8`, `FLOAT4` or `FLOAT8` column.
        Number(f64),
        /// A `BYTEA` column byte for byte, or a column of the TEXT family.
        Text(Bytes),
    }

    /// A row: column name to value. A `NULL` column is absent (`nil`).
    pub type Row = HashMap<String, Cell>;

    /// Why a database could not be opened.
    #[derive(Debug, Serialize, thiserror::Error, LuaError)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum OpenError {
        /// The URL is not a Postgres URL.
        #[error("{reason}")]
        InvalidUrl {
            /// What is wrong with it.
            reason: String,
        },
        /// No connection was made: nothing answers at the address, or the server refused the user or the database.
        #[error("{reason}")]
        Connect {
            /// What the driver or the server said.
            reason: String,
        },
    }

    /// Which constraint refused a change.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Shape)]
    #[serde(rename_all = "snake_case")]
    pub enum Violation {
        /// A UNIQUE or PRIMARY KEY constraint.
        Unique,
        /// A FOREIGN KEY constraint.
        ForeignKey,
        /// A NOT NULL constraint.
        NotNull,
        /// A CHECK constraint.
        Check,
        /// An EXCLUDE constraint.
        Exclusion,
    }

    /// Why a statement failed.
    #[derive(Debug, Serialize, thiserror::Error, LuaError)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum Error {
        /// `close` was called on this database.
        #[error("database is closed")]
        Closed,
        /// A constraint refused the change.
        #[error("{reason}")]
        Constraint {
            /// Which constraint it was.
            violation: Violation,
            /// What the server said.
            reason: String,
            /// The SQLSTATE the server gave (`23505` for a unique violation).
            code: Option<String>,
        },
        /// The server refused the statement: a syntax error, a missing table, a parameter of the wrong type, fewer
        /// values than placeholders.
        #[error("{reason}")]
        Database {
            /// What the server said.
            reason: String,
            /// The SQLSTATE the server gave (`42601` for a syntax error).
            code: Option<String>,
        },
        /// The connection to the server failed or broke.
        #[error("{reason}")]
        Connection {
            /// What the driver said.
            reason: String,
        },
        /// Every connection of the pool stayed busy for as long as a call waits for one.
        #[error("timed out waiting for a free connection")]
        PoolTimedOut,
        /// A column has a type with no Lua form.
        #[error("unsupported column type {type_name} of column {column}; cast to text in SQL")]
        UnsupportedColumn {
            /// The column's name.
            column: String,
            /// The column's Postgres type (`NUMERIC`, `JSONB`, `TIMESTAMPTZ`).
            type_name: String,
        },
        /// A column's value could not be read as what its type says.
        #[error("column {column}: {reason}")]
        Decode {
            /// The column's name.
            column: String,
            /// What the driver said.
            reason: String,
        },
        /// Anything else the driver reported.
        #[error("{reason}")]
        Other {
            /// What went wrong.
            reason: String,
        },
    }

    impl From<sqlx::Error> for Error {
        fn from(error: sqlx::Error) -> Self {
            match error {
                sqlx::Error::Database(refusal) => {
                    let reason = refusal.message().to_owned();
                    let code = refusal.code().map(|code| code.into_owned());
                    let violation = match refusal.kind() {
                        ErrorKind::UniqueViolation => Violation::Unique,
                        ErrorKind::ForeignKeyViolation => Violation::ForeignKey,
                        ErrorKind::NotNullViolation => Violation::NotNull,
                        ErrorKind::CheckViolation => Violation::Check,
                        ErrorKind::ExclusionViolation => Violation::Exclusion,
                        _ => return Error::Database { reason, code },
                    };
                    Error::Constraint {
                        violation,
                        reason,
                        code,
                    }
                }
                sqlx::Error::PoolClosed => Error::Closed,
                sqlx::Error::PoolTimedOut => Error::PoolTimedOut,
                sqlx::Error::Io(_) | sqlx::Error::Tls(_) | sqlx::Error::Protocol(_) => {
                    Error::Connection {
                        reason: error.to_string(),
                    }
                }
                other => Error::Other {
                    reason: other.to_string(),
                },
            }
        }
    }

    /// `sql` with `params` bound, a `None` as `NULL`. The SQL is the caller's by design (`AssertSqlSafe`):
    /// running SQL text is what this module is for, and values reach the server only as bound parameters.
    fn bound(sql: &str, params: Vec<Option<Param>>) -> Query<'_, Postgres, PgArguments> {
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for value in params {
            query = match value {
                None => query.bind(Option::<i64>::None),
                Some(Param::Boolean(flag)) => query.bind(flag),
                Some(Param::Number(number))
                    if number.fract() == 0.0 && (-INT8_END..INT8_END).contains(&number) =>
                {
                    // whole and in range: the cast is exact
                    #[allow(clippy::cast_possible_truncation)]
                    query.bind(number as i64)
                }
                Some(Param::Number(number)) => query.bind(number),
                Some(Param::Text(Bytes(bytes))) => match String::from_utf8(bytes) {
                    Ok(text) => query.bind(text),
                    Err(not_text) => query.bind(not_text.into_bytes()),
                },
            };
        }
        query
    }

    fn read_row(row: &PgRow) -> Result<Row, Error> {
        let columns = row.columns();
        let mut out = Row::with_capacity(columns.len());
        for column in columns {
            let index = column.ordinal();
            let decode = |error: sqlx::Error| Error::Decode {
                column: column.name().to_owned(),
                reason: error.to_string(),
            };
            let raw = row.try_get_raw(index).map_err(decode)?;
            if raw.is_null() {
                continue;
            }
            // Postgres is strict about widths (INT4 through i32, FLOAT4 through f32): each type is read as itself
            let cell = match raw.type_info().name() {
                "BOOL" => Cell::Boolean(row.try_get(index).map_err(decode)?),
                "INT2" => Cell::Number(f64::from(row.try_get::<i16, _>(index).map_err(decode)?)),
                "INT4" => Cell::Number(f64::from(row.try_get::<i32, _>(index).map_err(decode)?)),
                // a Lua number is a double: an INT8 past 2^53 loses its low bits
                #[allow(clippy::cast_precision_loss)]
                "INT8" => Cell::Number(row.try_get::<i64, _>(index).map_err(decode)? as f64),
                "FLOAT4" => Cell::Number(f64::from(row.try_get::<f32, _>(index).map_err(decode)?)),
                "FLOAT8" => Cell::Number(row.try_get(index).map_err(decode)?),
                "BYTEA" => Cell::Text(Bytes(row.try_get(index).map_err(decode)?)),
                text if is_text_type(text) => Cell::Text(Bytes(
                    row.try_get::<String, _>(index)
                        .map_err(decode)?
                        .into_bytes(),
                )),
                other => {
                    return Err(Error::UnsupportedColumn {
                        column: column.name().to_owned(),
                        type_name: other.to_owned(),
                    });
                }
            };
            out.insert(column.name().to_owned(), cell);
        }
        Ok(out)
    }

    /// A pool of connections to one Postgres database.
    #[derive(Clone, Object)]
    pub struct Database {
        /// `None` only while the database is being dropped (see `Drop`).
        pool: Option<PgPool>,
        /// The runtime the pool's connections live on; the one the module started for `open`.
        runtime: &'static Runtime,
    }

    impl Database {
        /// The pool, unless it was closed.
        fn pool(&self) -> Result<&PgPool, Error> {
            match &self.pool {
                Some(pool) if !pool.is_closed() => Ok(pool),
                _ => Err(Error::Closed),
            }
        }
    }

    impl Drop for Database {
        /// A pool lets go of its connections through its runtime, so the last owner drops it inside that runtime's
        /// context: the script's thread, where the garbage collector runs, has none.
        fn drop(&mut self) {
            let _context = self.runtime.enter();
            drop(self.pool.take());
        }
    }

    /// Open a pool of connections to a Postgres database, and make the first. `url` is a standard Postgres URL:
    /// `postgres://user:pass@host:5432/dbname`. The call blocks until the first connection is made or fails.
    ///
    /// ```luau
    /// local db, err = sqlx_postgres.open("not-a-url")
    /// assert(db == nil and err ~= nil and err.kind == "invalid_url")
    /// ```
    pub fn open(url: String) -> Result<Database, OpenError> {
        let options = PgConnectOptions::from_str(&url).map_err(|error| OpenError::InvalidUrl {
            reason: error.to_string(),
        })?;
        let runtime = runtime().map_err(|reason| OpenError::Connect { reason })?;
        match runtime.block_on(PoolOptions::<Postgres>::new().connect_with(options)) {
            Ok(pool) => Ok(Database {
                pool: Some(pool),
                runtime,
            }),
            Err(error) => Err(OpenError::Connect {
                reason: error.to_string(),
            }),
        }
    }

    #[mlua_ir::object]
    impl Database {
        /// Run one statement; how many rows it changed. The call blocks until the server answers.
        pub fn execute(&self, sql: String, params: Variadic<Option<Param>>) -> Result<u64, Error> {
            let pool = self.pool()?;
            Ok(self
                .runtime
                .block_on(bound(&sql, params.0).execute(pool))?
                .rows_affected())
        }

        /// Run one SELECT; every row, in order. A column of a type with no Lua form is `unsupported_column`: cast
        /// it to text in the SQL. The call blocks until the server answers.
        pub fn query(
            &self,
            sql: String,
            params: Variadic<Option<Param>>,
        ) -> Result<Vec<Row>, Error> {
            let pool = self.pool()?;
            self.runtime
                .block_on(bound(&sql, params.0).fetch_all(pool))?
                .iter()
                .map(read_row)
                .collect()
        }

        /// Run one SELECT; its first row, or `nil` when it has none. A column of a type with no Lua form is
        /// `unsupported_column`: cast it to text in the SQL. The call blocks until the server answers.
        pub fn query_one(
            &self,
            sql: String,
            params: Variadic<Option<Param>>,
        ) -> Result<Option<Row>, Error> {
            let pool = self.pool()?;
            self.runtime
                .block_on(bound(&sql, params.0).fetch_optional(pool))?
                .as_ref()
                .map(read_row)
                .transpose()
        }

        /// Close every connection of the pool, waiting for the ones in use. Later calls on this database fail
        /// with `closed`; closing again does nothing.
        pub fn close(&self) {
            // closing a closed pool returns at once, so there is nothing to ask first
            self.pool
                .iter()
                .for_each(|pool| self.runtime.block_on(pool.close()));
        }
    }
}

neoc_module::module!(sqlx_postgres, api);

#[cfg(all(test, not(feature = "module")))]
#[path = "lib_tests.rs"]
mod tests;
