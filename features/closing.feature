Feature: Close a database
  As a script author
  I want to close a database, and to be told when I use it afterwards
  So that a connection is never left open by mistake and never used after it is gone

  Background:
    Given a PostgreSQL server
    And the server answers "SELECT 1" with rows:
      | one:int4 |
      | 1        |

  Scenario: Closing is idempotent
    When I run: local db = assert(sqlx_postgres.open("{url}")); assert(assert(db:query_one("SELECT 1")).one == 1); db:close(); db:close(); db:close()
    Then the script succeeds

  Scenario Outline: Every call on a closed database fails with closed
    When I run: local db = assert(sqlx_postgres.open("{url}")); db:close(); local value, err = db:<method>("SELECT 1"); assert(value == nil and err.kind == "closed" and err.op == "sqlx_postgres.Database:<method>", tostring(err)); assert(tostring(err) == "sqlx_postgres.Database:<method>: closed: database is closed", tostring(err))
    Then the script succeeds

    Examples:
      | method    |
      | execute   |
      | query     |
      | query_one |

  Scenario: A database that is never closed does not stop the script from ending
    When I run: local db = assert(sqlx_postgres.open("{url}")); assert(assert(db:query_one("SELECT 1")).one == 1); db = nil
    Then the script succeeds
