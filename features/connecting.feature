Feature: Open a pool of connections to a PostgreSQL database
  As a script author
  I want to open a database from a URL and be told why it could not be opened
  So that I can tell a mistyped URL from a server that is down

  Scenario: A URL that is not a PostgreSQL URL is refused with its reason
    When I run: local db, err = sqlx_postgres.open("not-a-url"); assert(db == nil and err.kind == "invalid_url" and err.op == "sqlx_postgres.open" and #err.reason > 0, tostring(err)); assert(tostring(err):find("sqlx_postgres.open: invalid_url: ", 1, true), tostring(err))
    Then the script succeeds

  Scenario: A URL that is not a string is refused as an argument
    When I call sqlx_postgres.open(5)
    Then the call raises "sqlx_postgres.open: argument #1 'url'"

  Scenario: A server that answers opens a database
    Given a PostgreSQL server
    And the server answers "SELECT 1" with rows:
      | one:int4 |
      | 1        |
    When I run: local db, err = sqlx_postgres.open("{url}"); assert(err == nil and db ~= nil); assert(assert(db:query_one("SELECT 1")).one == 1)
    Then the script succeeds

  Scenario: A server that does not speak PostgreSQL is a connect error
    When I run: local db, err = sqlx_postgres.open("postgres://fixture@127.0.0.1:{garbage}/fixture"); assert(db == nil and err.kind == "connect" and err.op == "sqlx_postgres.open" and #err.reason > 0, tostring(err))
    Then the script succeeds

  # sqlx keeps trying a refused connection until its 30 second wait for a connection ends, so this scenario takes that long
  Scenario: Nothing listening is a connect error, after sqlx's wait
    When I run: local db, err = sqlx_postgres.open("postgres://fixture@127.0.0.1:{closed}/fixture"); assert(db == nil and err.kind == "connect" and err.message == err.reason and #err.reason > 0, tostring(err))
    Then the script succeeds
