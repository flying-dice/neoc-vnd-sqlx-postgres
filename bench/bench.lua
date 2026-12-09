-- sqlx_postgres's operations for the kit's bench: this module under neoc, calling bench/server.py, a loopback server that
-- speaks the PostgreSQL protocol (workloads.lua), over one pool; and, as the reference, a real PostgreSQL client for the
-- same operations against the same server.
--
-- The reference is leafo/pgmoon at its v1.18.0 commit (bench/kit.toml), the usual PostgreSQL client in Lua, run on the
-- kit's LuaJIT as it is published. It takes its sockets from LuaSocket's `socket` module, which this LuaJIT does not
-- have, so the reference side below registers bench/luasocket_ffi.lua (the part of LuaSocket's API that pgmoon uses,
-- over LuaJIT's FFI and the C library's sockets, loopback only) as that module. A client is not a fake because it speaks
-- through that: every byte pgmoon sends and parses is its own.
--
-- What is the same work on both sides: the statements of workloads.lua, over the loopback, each answered by the server
-- in the way its client asks (sqlx: the extended protocol, binary values; pgmoon: the simple protocol for a statement
-- without parameters and the extended protocol, with text values, for one with), and every result decoded into Lua
-- values and checked by the same digest, so a side that decodes a row wrongly fails instead of being fast. What is not
-- offered by the reference: query_one, which pgmoon has no operation for (it returns the rows of a query), so that
-- operation is reported not provided and gated against nothing, as the module's own timing.
local harness = require("harness")
local workloads = require("workloads")

-- A side's client: its way to run an INSERT (the affected rows), to query (the rows), to query one row (nil: it has no
-- such operation), and to end the server.
local client
-- Under neoc the module and @lute/process (which starts the server) load; under the reference's LuaJIT they do not.
local found, process = pcall(require, "@lute/process")
if found then
	local sqlx_postgres = require("sqlx_postgres")
	local db = assert(sqlx_postgres.open(workloads.start(process)))
	client = {
		execute = function(statement, ...)
			return assert(db:execute(statement, ...))
		end,
		query = function(statement)
			return assert(db:query(statement))
		end,
		query_one = function(statement)
			return assert(db:query_one(statement))
		end,
		stop = function()
			workloads.stop(db)
		end,
	}
else
	-- pgmoon asks LuaSocket for its sockets when it is told socket_type = "luasocket", and for its mime
	package.preload["socket"] = function()
		return require("luasocket_ffi")
	end
	package.preload["mime"] = function()
		return require("luasocket_ffi").mime
	end
	local pgmoon = require("pgmoon")
	local pg = pgmoon.new({
		host = "127.0.0.1",
		port = workloads.start_popen(),
		user = "bench",
		database = "bench",
		socket_type = "luasocket",
	})
	pg:settimeout(10000) -- milliseconds: a server that stops answering fails the bench instead of hanging it
	assert(pg:connect())
	client = {
		execute = function(statement, ...)
			local result = assert(pg:query(statement, ...))
			return result.affected_rows
		end,
		query = function(statement)
			return assert(pg:query(statement))
		end,
		stop = function()
			workloads.stop_with(function(statement)
				return pg:query(statement)
			end)
		end,
	}
end

-- An operation: its name, and the call and the check when this side can make it.
local function operation(name, call, check)
	if not call then
		return { name = name }
	end
	return { name = name, fn = call, check = check }
end

local sql = workloads.sql
local operations = {
	operation("execute_insert", function()
		return client.execute(sql.insert, 1, "alice")
	end, function(affected)
		return "execute_insert affected=" .. affected
	end),
	operation("query_small", function()
		return client.query(sql.small)
	end, function(rows)
		return workloads.digest("query_small", rows)
	end),
	operation("query_large", function()
		return client.query(sql.large)
	end, function(rows)
		return workloads.digest("query_large", rows)
	end),
	operation(
		"query_one",
		client.query_one and function()
			return client.query_one(sql.small)
		end,
		function(row)
			return workloads.digest("query_one", { row })
		end
	),
}
harness.run(operations)
client.stop()
