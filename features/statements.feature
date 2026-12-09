Feature: Run statements and read what they return
  As a script author
  I want to execute statements, query rows and fetch one row
  So that I can use a PostgreSQL database from a script

  Background:
    Given a PostgreSQL server

  Scenario: execute says how many rows a statement changed
    Given the server answers "CREATE TABLE users (id INT PRIMARY KEY, name TEXT)" with the command "CREATE TABLE"
    And the server answers "INSERT INTO users (id, name) VALUES ($1, $2)" with the command "INSERT 0 1"
    And the server answers "UPDATE users SET name = $1" with the command "UPDATE 2"
    And the server answers "DELETE FROM users WHERE id > 99" with the command "DELETE 0"
    When I run:
      """
      local db = assert(sqlx_postgres.open("{url}"))
      assert(db:execute("CREATE TABLE users (id INT PRIMARY KEY, name TEXT)") == 0)
      assert(db:execute("INSERT INTO users (id, name) VALUES ($1, $2)", 1, "alice") == 1)
      assert(db:execute("UPDATE users SET name = $1", "x") == 2)
      assert(db:execute("DELETE FROM users WHERE id > 99") == 0)
      """
    Then the script succeeds

  Scenario: query returns every row, in order, as tables from column name to value
    Given the server answers "SELECT id, name FROM users ORDER BY id" with rows:
      | id:int4 | name:text |
      | 1       | alice     |
      | 2       | bob       |
      | 3       | carol     |
    When I run:
      """
      local db = assert(sqlx_postgres.open("{url}"))
      local rows = assert(db:query("SELECT id, name FROM users ORDER BY id"))
      assert(#rows == 3)
      assert(rows[1].id == 1 and rows[1].name == "alice")
      assert(rows[2].id == 2 and rows[2].name == "bob")
      assert(rows[3].id == 3 and rows[3].name == "carol")
      """
    Then the script succeeds

  Scenario: query of nothing returns an empty list
    Given the server answers "SELECT * FROM users WHERE id > 99" with rows:
      | id:int4 | name:text |
    When I run: local db = assert(sqlx_postgres.open("{url}")); local rows, err = db:query("SELECT * FROM users WHERE id > 99"); assert(err == nil and #rows == 0)
    Then the script succeeds

  Scenario: query_one returns the first row, or nil and no error when there is none
    Given the server answers "SELECT id, name FROM users" with rows:
      | id:int4 | name:text |
      | 1       | alice     |
      | 2       | bob       |
    And the server answers "SELECT id FROM users WHERE id = $1" with rows:
      | id:int4 |
    When I run:
      """
      local db = assert(sqlx_postgres.open("{url}"))
      local row, err = db:query_one("SELECT id, name FROM users")
      assert(err == nil and row.id == 1 and row.name == "alice")
      local none, none_err = db:query_one("SELECT id FROM users WHERE id = $1", 999)
      assert(none == nil and none_err == nil)
      """
    Then the script succeeds

  Scenario: The same statement can run again and again
    Given the server answers "SELECT 1" with rows:
      | one:int4 |
      | 1        |
    When I run: local db = assert(sqlx_postgres.open("{url}")); for _ = 1, 20 do assert(assert(db:query_one("SELECT 1")).one == 1) end
    Then the script succeeds
