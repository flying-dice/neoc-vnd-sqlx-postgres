-- The statements sqlx_postgres is measured and specified with, defined once. Plain Lua (it also loads under the kit's
-- LuaJIT, where the reference side lists the operations) that runs unchanged under neoc
-- and inside benches/units.rs: bench.lua times them through the module against bench/server.py, a loopback server that
-- speaks the PostgreSQL protocol and answers exactly these statements (it has no tables: a statement's text picks its
-- answer), and benches/units.rs counts the instructions of the same calls against its own loopback fixture.
--
-- The rows (row i of any result set) are the same on every side; the server's and the fixture's copies of `row` are
-- checked by `digest`, which both sides' answers must agree with:
--   id     INT8    i
--   name   TEXT    "user-<i>"
--   score  FLOAT8  i / 2
--   active BOOL    i is even
--   blob   BYTEA   16 bytes, each string.char(i % 256)
local workloads = {}

-- Small enough that the cost of a call shows, large enough that the cost per row does.
workloads.sizes = { small = 10, large = 1000 }

workloads.sql = {
	insert = "INSERT INTO bench (id, name) VALUES ($1, $2)",
	small = "SELECT id, name, score, active, blob FROM bench_small",
	large = "SELECT id, name, score, active, blob FROM bench_large",
}

-- Row i, as the module returns it.
function workloads.row(i)
	return {
		id = i,
		name = "user-" .. i,
		score = i / 2,
		active = i % 2 == 0,
		blob = string.rep(string.char(i % 256), 16),
	}
end

-- What a side reports for the rows of an answer, identical on every side that answered it right: the count, the ids'
-- sum, the active rows, the bytes of every name and blob, and the last row. A row that is not the one `row(i)` says is
-- an error, so that two sides that are both wrong can never agree on the text.
function workloads.digest(name, rows)
	local ids, active, bytes = 0, 0, 0
	for i, got in ipairs(rows) do
		local want = workloads.row(i)
		for key, value in pairs(want) do
			if got[key] ~= value then
				error(string.format("%s: row %d column %s is %s, expected %s", name, i, key, tostring(got[key]), tostring(value)), 2)
			end
		end
		ids = ids + got.id
		if got.active then
			active = active + 1
		end
		bytes = bytes + #got.name + #got.blob
	end
	return string.format("%s rows=%d ids=%d active=%d bytes=%d", name, #rows, ids, active, bytes)
end

-- The server's script: it waits (at most 10 s) until the server has written its port, and prints it with anything else the
-- server printed. The server runs on after the script, ends when a connection sends it the statement `QUIT` (see
-- `workloads.stop`), and ends by itself 60 s after its last message.
local START = 'f=$(mktemp); python3 -u server.py > "$f" 2>&1 < /dev/null & i=0; '
	.. 'while [ ! -s "$f" ] && [ "$i" -lt 500 ]; do sleep 0.02; i=$((i+1)); done; cat "$f"; rm -f "$f"'

local function port_of(stdout, stderr)
	local port = tonumber(string.match(stdout, "^(%d+)\n"))
	assert(port, "the loopback server did not start: " .. stdout .. stderr)
	return port
end

-- Starts the server with `process.run` of `@lute/process` from the folder bench/ is staged in, and returns the URL of its
-- database.
function workloads.start(process)
	local done = process.run({ "sh", "-c", START })
	return "postgres://bench@127.0.0.1:" .. port_of(done.stdout, done.stderr) .. "/bench"
end

-- The same under plain LuaJIT, which has no `@lute/process`: `io.popen` from the folder bench/ is staged in. Returns
-- the server's port; its database is "bench", for the user "bench", at 127.0.0.1.
function workloads.start_popen()
	local pipe = assert(io.popen(START, "r"))
	local stdout = pipe:read("*a")
	pipe:close()
	return port_of(stdout, "")
end

-- Ends the server: the statement QUIT makes it exit, so the call fails with a connection error, which is ignored.
-- `stop` is given the module's database and `stop_with` any other client's way of running a statement.
function workloads.stop(db)
	pcall(db.execute, db, "QUIT")
end

function workloads.stop_with(run)
	pcall(run, "QUIT")
end

return workloads
