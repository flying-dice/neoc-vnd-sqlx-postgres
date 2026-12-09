Feature: Know why a statement failed
  As a script author
  I want a failure to be a typed error that says what went wrong
  So that my script can tell a constraint from a syntax error from a broken connection

  Background:
    Given a PostgreSQL server

  Scenario Outline: A statement the server refuses is a database error with its SQLSTATE, from every call
    When I run: local db = assert(sqlx_postgres.open("{url}")); local value, err = db:<method>("NOT VALID SQL"); assert(value == nil and err.kind == "database" and err.code == "42601" and err.op == "sqlx_postgres.Database:<method>", tostring(err)); assert(#err.reason > 0 and err.message == err.reason)
    Then the script succeeds

    Examples:
      | method    |
      | execute   |
      | query     |
      | query_one |

  Scenario Outline: A constraint the server enforces is a constraint error naming which
    Given the server answers "INSERT INTO t VALUES (1)" with the error <code> "<message>"
    When I run: local db = assert(sqlx_postgres.open("{url}")); local n, err = db:execute("INSERT INTO t VALUES (1)"); assert(n == nil and err.kind == "constraint" and err.violation == "<violation>" and err.code == "<code>" and err.reason == "<message>", tostring(err)); assert(tostring(err) == "sqlx_postgres.Database:execute: constraint: <message>", tostring(err))
    Then the script succeeds

    Examples:
      | code  | violation   | message                                   |
      | 23505 | unique      | duplicate key value violates unique constraint |
      | 23503 | foreign_key | violates foreign key constraint           |
      | 23502 | not_null    | null value in column violates not-null constraint |
      | 23514 | check       | new row violates check constraint         |
      | 23P01 | exclusion   | conflicting key value violates exclusion constraint |

  Scenario: Any other error the server gives is a database error with its code
    Given the server answers "SELECT boom" with the error 22012 "division by zero"
    When I run: local db = assert(sqlx_postgres.open("{url}")); local rows, err = db:query("SELECT boom"); assert(rows == nil and err.kind == "database" and err.code == "22012" and err.reason == "division by zero", tostring(err))
    Then the script succeeds

  Scenario: A failure leaves the database usable
    Given the server answers "SELECT boom" with the error 22012 "division by zero"
    And the server answers "SELECT 1" with rows:
      | one:int4 |
      | 1        |
    When I run: local db = assert(sqlx_postgres.open("{url}")); assert(db:query("SELECT boom") == nil); assert(assert(db:query_one("SELECT 1")).one == 1)
    Then the script succeeds

  Scenario: A connection that breaks is a connection error
    Given the server answers "SELECT hangup" by hanging up
    When I run: local db = assert(sqlx_postgres.open("{url}")); local rows, err = db:query("SELECT hangup"); assert(rows == nil and err.kind == "connection" and #err.reason > 0, tostring(err))
    Then the script succeeds
