Feature: Bind values to a statement's placeholders
  As a script author
  I want the arguments after the SQL to be bound as typed parameters
  So that values reach the server as values, never as SQL text

  Background:
    Given a PostgreSQL server

  Scenario Outline: A value binds as the type its Lua form says
    Given the server answers "INSERT INTO t VALUES ($1)" with the command "INSERT 0 1"
    When I run: local db = assert(sqlx_postgres.open("{url}")); assert(db:execute("INSERT INTO t VALUES ($1)", <value>) == 1)
    Then the server was sent "INSERT INTO t VALUES ($1)" with the parameter types <type>

    Examples:
      | value           | type   |
      | true            | bool   |
      | false           | bool   |
      | 7               | int8   |
      | -7              | int8   |
      | 2 ^ 40          | int8   |
      | 3.14            | float8 |
      | 2 ^ 63          | float8 |
      | -(2 ^ 63)       | int8   |
      | 1 / 0           | float8 |
      | "text"          | text   |
      | ""              | text   |
      | "héllo"         | text   |
      | "\\255\\0"      | bytea  |
      | nil             | int8   |

  Scenario: Values are bound in order, the first to $1, and reach the server byte for byte
    Given the server answers "INSERT INTO t VALUES ($1, $2, $3)" with the command "INSERT 0 1"
    When I run: local db = assert(sqlx_postgres.open("{url}")); assert(db:execute("INSERT INTO t VALUES ($1, $2, $3)", "first", "second", "third") == 1)
    Then the server was sent "INSERT INTO t VALUES ($1, $2, $3)" with the parameter bytes 'first', 'second', 'third'

  Scenario: A statement without placeholders takes no parameters
    Given the server answers "DELETE FROM t" with the command "DELETE 3"
    When I run: local db = assert(sqlx_postgres.open("{url}")); assert(db:execute("DELETE FROM t") == 3)
    Then the server was sent "DELETE FROM t" with no parameters

  Scenario: A nil in the middle and at the end binds NULL
    Given the server answers "INSERT INTO t VALUES ($1, $2, $3)" with the command "INSERT 0 1"
    When I run: local db = assert(sqlx_postgres.open("{url}")); assert(db:execute("INSERT INTO t VALUES ($1, $2, $3)", 1, nil, nil) == 1)
    Then the server was sent "INSERT INTO t VALUES ($1, $2, $3)" with the parameter types int8, int8, int8

  Scenario Outline: A value that is not a boolean, a number or a string is refused as an argument
    Given the server answers "SELECT 1" with the command "SELECT 1"
    When I run: local db = assert(sqlx_postgres.open("{url}")); local ok, e = pcall(db.execute, db, "SELECT 1", <value>); assert(not ok and tostring(e):find("sqlx_postgres.Database:execute", 1, true), tostring(e))
    Then the script succeeds

    Examples:
      | value                |
      | {}                   |
      | { 1, 2 }             |
      | function() end       |
      | coroutine.create(print) |

  Scenario: A buffer binds like the string of its bytes
    Given the server answers "INSERT INTO t VALUES ($1, $2)" with the command "INSERT 0 1"
    When I run: local db = assert(sqlx_postgres.open("{url}")); assert(db:execute("INSERT INTO t VALUES ($1, $2)", buffer.fromstring("raw"), buffer.fromstring("\255")) == 1)
    Then the server was sent "INSERT INTO t VALUES ($1, $2)" with the parameter types text, bytea

  Scenario: SQL that is not a string is refused as an argument
    When I run: local db = assert(sqlx_postgres.open("{url}")); for _, sql in { 5, {}, true } do local ok, e = pcall(db.query, db, sql); assert(not ok and tostring(e):find("sqlx_postgres.Database:query: argument #1 'sql'", 1, true), tostring(e)) end
    Then the script succeeds
