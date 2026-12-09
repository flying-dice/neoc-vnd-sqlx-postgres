Feature: Read a row's values as Lua values
  As a script author
  I want each column to arrive as the Lua value its type calls for
  So that I never decode bytes by hand, and am told when a type has no Lua form

  Background:
    Given a PostgreSQL server

  Scenario Outline: A column of <type> is a <lua>
    Given the server answers "SELECT v FROM typed" with rows:
      | v:<type> |
      | <value>  |
    When I run: local db = assert(sqlx_postgres.open("{url}")); local row = assert(db:query_one("SELECT v FROM typed")); assert(row.v == <expected> and type(row.v) == "<lua>", tostring(row.v))
    Then the script succeeds

    Examples:
      | type    | lua     | value      | expected    |
      | bool    | boolean | true       | true        |
      | bool    | boolean | false      | false       |
      | int2    | number  | -7         | -7          |
      | int4    | number  | 100000     | 100000      |
      | int8    | number  | 1099511627776 | 2 ^ 40   |
      | float4  | number  | 0.5        | 0.5         |
      | float8  | number  | 3.14       | 3.14        |
      | text    | string  | héllo      | "héllo"     |
      | varchar | string  | varying    | "varying"   |
      | bpchar  | string  | abc        | "abc"       |
      | name    | string  | pg_class   | "pg_class"  |
      | unknown | string  | whatever   | "whatever"  |
      | bytea   | string  | \\x00010203fe | "\\0\\1\\2\\3\\254" |

  Scenario: NULL is nil, so the key is absent
    Given the server answers "SELECT a, b FROM nulls" with rows:
      | a:int4 | b:text |
      | 1      | NULL   |
    When I run: local db = assert(sqlx_postgres.open("{url}")); local row = assert(db:query_one("SELECT a, b FROM nulls")); assert(row.a == 1 and row.b == nil and next(row, "a") == nil)
    Then the script succeeds

  Scenario Outline: A column of a type with no Lua form says to cast it to text
    Given the server answers "SELECT v FROM exotic" with rows:
      | v:<type> |
      | <value>  |
    When I run:
      """
      local db = assert(sqlx_postgres.open("{url}"))
      local one, err = db:query_one("SELECT v FROM exotic")
      assert(one == nil and err.kind == "unsupported_column" and err.column == "v" and err.type_name == "<name>", tostring(err))
      assert(string.find(err.message, "cast to text in SQL", 1, true), err.message)
      local all, all_err = db:query("SELECT v FROM exotic")
      assert(all == nil and all_err.kind == "unsupported_column")
      """
    Then the script succeeds

    Examples:
      | type    | value | name    |
      | numeric | 1     | NUMERIC |
      | jsonb   | {}    | JSONB   |

  Scenario: Text that is not UTF-8 in a text column is a decode error naming the column
    Given the server answers "SELECT n, t FROM broken" with rows:
      | n:int4 | t:text |
      | 1      | \\xff  |
    When I run: local db = assert(sqlx_postgres.open("{url}")); local rows, err = db:query("SELECT n, t FROM broken"); assert(rows == nil and err.kind == "decode" and err.column == "t", tostring(err)); assert(tostring(err):find("sqlx_postgres.Database:query: decode: column t: ", 1, true), tostring(err))
    Then the script succeeds
