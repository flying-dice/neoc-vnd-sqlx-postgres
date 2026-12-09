"""The loopback PostgreSQL server the bench of sqlx_postgres measures against (see bench/workloads.lua).

    python3 -u server.py        # prints its port on the first line, then serves on 127.0.0.1

It speaks the protocol's startup, its extended query protocol (Parse, Describe, Bind, Execute, Sync, Close) and its
simple query protocol (Query), and answers the statements of workloads.lua by their exact text. Each client gets the
result format it asks for, as a server does: the binary format sqlx asks for at Bind, the text format pgmoon (the
reference's client, bench/pgmoon_socket.lua) asks for, and the text format a simple Query always answers in. It has no
tables and runs no SQL; the INSERT is answered only for the parameters workloads.lua binds (1 and "alice"), whatever the
format they come in. One process, one event loop, one task per connection. Only Python's standard library, and only the
loopback address. It ends when a client sends the statement QUIT, and 60 seconds after its last message.
"""

import asyncio
import os
import struct

IDLE_SECONDS = 60
SMALL, LARGE = 10, 1000  # bench/workloads.lua's sizes

INT8, TEXT, FLOAT8, BOOL, BYTEA = 20, 25, 701, 16, 17
COLUMNS = [("id", INT8), ("name", TEXT), ("score", FLOAT8), ("active", BOOL), ("blob", BYTEA)]


def row(i):
    """Row i, as bench/workloads.lua's `row` says, in the binary format of each column."""
    return [
        struct.pack(">q", i),
        b"user-%d" % i,
        struct.pack(">d", i / 2),
        b"\x01" if i % 2 == 0 else b"\x00",
        bytes([i % 256]) * 16,
    ]


def row_text(i):
    """Row i in the text format: what PostgreSQL prints for each column."""
    score = repr(i / 2)
    return [
        b"%d" % i,
        b"user-%d" % i,
        (score[:-2] if score.endswith(".0") else score).encode(),
        b"t" if i % 2 == 0 else b"f",
        b"\\x" + (bytes([i % 256]) * 16).hex().encode(),
    ]


def rows(n):
    return [row(i) for i in range(1, n + 1)]


def rows_text(n):
    return [row_text(i) for i in range(1, n + 1)]


# What a client binds for the INSERT: id 1 and name "alice".
INSERT = "INSERT INTO bench (id, name) VALUES ($1, $2)"
INSERT_BOUND = (1, "alice")
BINARY_NUMBERS = {2: ">h", 4: ">i", 8: ">q"}  # by length: an integer parameter of the width the client chose


def format_of(formats, k):
    """Bind's format code (0 text, 1 binary) of parameter or column k: none given is all text, one is every one's."""
    return formats[k] if len(formats) > 1 else formats[0] if formats else 0


def bound(types, formats, values):
    """Whether a Bind's parameters are the INSERT's, 1 and "alice", whatever width and format the client sends them in."""
    if len(values) != 2 or None in values:
        return False
    try:
        if format_of(formats, 0) == 1:
            number = struct.unpack(">d" if types[:1] == [701] else BINARY_NUMBERS[len(values[0])], values[0])[0]
        else:
            number = float(values[0].decode())
        return (number, values[1].decode()) == INSERT_BOUND
    except (KeyError, ValueError, struct.error):
        return False


# The statements of workloads.lua: SQL -> (columns, rows, command tag)
# and, for a client that asks for the text format, the same rows in it
ANSWERS = {
    INSERT: ([], [], "INSERT 0 1"),
    "SELECT id, name, score, active, blob FROM bench_small": (COLUMNS, rows(SMALL), "SELECT %d" % SMALL),
    "SELECT id, name, score, active, blob FROM bench_large": (COLUMNS, rows(LARGE), "SELECT %d" % LARGE),
}
TEXT_ROWS = {
    "SELECT id, name, score, active, blob FROM bench_small": rows_text(SMALL),
    "SELECT id, name, score, active, blob FROM bench_large": rows_text(LARGE),
}


def message(kind, body=b""):
    return kind + struct.pack(">I", len(body) + 4) + body


def error(code, text):
    fields = b"".join(f + v.encode() + b"\0" for f, v in ((b"S", "ERROR"), (b"V", "ERROR"), (b"C", code), (b"M", text)))
    return message(b"E", fields + b"\0")


def cstr(data):
    end = data.index(b"\0")
    return data[:end].decode(), data[end + 1:]


def row_description(columns, formats=()):
    """formats are Bind's result format codes; a statement, which is not bound yet, describes every column as text."""
    body = struct.pack(">H", len(columns))
    for k, (name, oid) in enumerate(columns):
        # name, table, column number, type, size, modifier, format
        body += name.encode() + b"\0" + struct.pack(">ihihih", 0, 0, oid, -1, -1, format_of(formats, k))
    return message(b"T", body)


def data_row(values):
    body = struct.pack(">H", len(values))
    for value in values:
        body += struct.pack(">i", len(value)) + value
    return message(b"D", body)


async def handle(reader, writer):
    statements = {}  # name -> (SQL, parameter types)
    portals = {}  # name -> (SQL, result format codes)
    failed = False
    try:
        while True:  # startup: a request for TLS is refused, the startup message accepted
            length = struct.unpack(">I", await reader.readexactly(4))[0]
            body = await reader.readexactly(length - 4)
            if body[:4] == struct.pack(">I", 80877103):
                writer.write(b"N")
                await writer.drain()
                continue
            break
        hello = message(b"R", struct.pack(">i", 0))
        for name, value in (("server_version", "16.0"), ("client_encoding", "UTF8"), ("server_encoding", "UTF8"),
                            ("standard_conforming_strings", "on"), ("integer_datetimes", "on"),
                            ("DateStyle", "ISO, MDY"), ("TimeZone", "UTC")):
            hello += message(b"S", f"{name}\0{value}\0".encode())
        hello += message(b"K", struct.pack(">ii", 1, 2)) + message(b"Z", b"I")
        writer.write(hello)
        await writer.drain()
        while True:
            head = await asyncio.wait_for(reader.readexactly(5), IDLE_SECONDS)
            kind, length = head[:1], struct.unpack(">I", head[1:])[0]
            body = await reader.readexactly(length - 4)
            arm()
            if kind == b"X":
                break
            if kind == b"S":
                failed = False
                writer.write(message(b"Z", b"I"))
            elif failed or kind == b"H":
                continue
            elif kind == b"Q":  # the simple query protocol: one statement without parameters, answered in text
                sql, _ = cstr(body)
                if sql == "QUIT":
                    os._exit(0)
                if sql in TEXT_ROWS:
                    out = row_description(ANSWERS[sql][0]) + b"".join(data_row(r) for r in TEXT_ROWS[sql])
                    writer.write(out + message(b"C", ANSWERS[sql][2].encode() + b"\0"))
                elif sql == INSERT:
                    writer.write(error("42P02", "there is no parameter $1"))
                else:
                    writer.write(error("42601", "syntax error at or near " + sql.split(" ")[0]))
                writer.write(message(b"Z", b"I"))
            elif kind == b"P":
                name, rest = cstr(body)
                sql, rest = cstr(rest)
                count = struct.unpack(">H", rest[:2])[0]
                types = list(struct.unpack(">%dI" % count, rest[2:2 + 4 * count]))
                if sql == "QUIT":
                    os._exit(0)
                if sql in ANSWERS:
                    statements[name] = (sql, types)
                    writer.write(message(b"1"))
                else:
                    failed = True
                    writer.write(error("42601", "syntax error at or near " + sql.split(" ")[0]))
            elif kind == b"D":
                name, _ = cstr(body[1:])
                if body[:1] == b"P":  # a portal: the result is described as it will be sent, with no parameters
                    sql, formats = portals[name]
                    columns = ANSWERS[sql][0]
                    writer.write(row_description(columns, formats) if columns else message(b"n"))
                else:
                    sql, types = statements[name]
                    out = message(b"t", struct.pack(">H", len(types)) + b"".join(struct.pack(">I", t) for t in types))
                    columns = ANSWERS[sql][0]
                    writer.write(out + (row_description(columns) if columns else message(b"n")))
            elif kind == b"B":
                portal, rest = cstr(body)
                name, rest = cstr(rest)
                sql, types = statements[name]
                count = struct.unpack(">H", rest[:2])[0]
                parameter_formats = list(struct.unpack(">%dH" % count, rest[2:2 + 2 * count]))
                rest = rest[2 + 2 * count:]
                count = struct.unpack(">H", rest[:2])[0]
                values, rest = [], rest[2:]
                for _ in range(count):
                    size = struct.unpack(">i", rest[:4])[0]
                    values.append(None if size < 0 else rest[4:4 + size])
                    rest = rest[4 + max(size, 0):]
                count = struct.unpack(">H", rest[:2])[0]
                formats = list(struct.unpack(">%dH" % count, rest[2:2 + 2 * count]))
                if sql == INSERT and not bound(types, parameter_formats, values):
                    failed = True
                    writer.write(error("22P02", 'the bench server answers only INSERT with the parameters 1 and "alice"'))
                else:
                    portals[portal] = (sql, formats)
                    writer.write(message(b"2"))
            elif kind == b"E":
                sql, formats = portals[cstr(body)[0]]
                _, answer_rows, tag = ANSWERS[sql]
                columns = len(ANSWERS[sql][0])
                if any(format_of(formats, k) == 0 for k in range(columns)):
                    text_rows = TEXT_ROWS[sql]
                    answer_rows = [[(t if format_of(formats, k) == 0 else r[k]) for k, (t, r) in enumerate(zip(tr, br))]
                                   for tr, br in zip(text_rows, answer_rows)]
                writer.write(b"".join(data_row(r) for r in answer_rows) + message(b"C", tag.encode() + b"\0"))
            elif kind == b"C":
                name = cstr(body[1:])[0]
                (statements if body[:1] == b"S" else portals).pop(name, None)
                writer.write(message(b"3"))
            else:
                failed = True
                writer.write(error("0A000", "the bench server does not speak this message: " + repr(kind)))
            await writer.drain()
    except (asyncio.IncompleteReadError, asyncio.TimeoutError, ConnectionError):
        pass
    finally:
        writer.close()


def arm():
    global idle
    idle.cancel()
    idle = asyncio.get_running_loop().call_later(IDLE_SECONDS, os._exit, 0)


async def main():
    global idle
    server = await asyncio.start_server(handle, "127.0.0.1", 0)
    print(server.sockets[0].getsockname()[1], flush=True)
    idle = asyncio.get_running_loop().call_later(IDLE_SECONDS, os._exit, 0)
    async with server:
        await server.serve_forever()


asyncio.run(main())
