-- The part of LuaSocket's API that pgmoon uses (socket.tcp(), then :connect(host, port), :send(data), :receive(n),
-- :settimeout(seconds), :close()), over LuaJIT's FFI and the C library's BSD sockets. This LuaJIT has no LuaSocket (and
-- no OpenResty cosockets outside nginx), and pgmoon takes its sockets from LuaSocket's `socket` module when it is
-- configured with socket_type = "luasocket", so bench.lua registers this file as that module: pgmoon itself, from its
-- pinned commit, runs unchanged.
--
-- What it does as LuaSocket does: a blocking socket, a receive buffer of 8 KiB that `receive(n)` reads from (LuaSocket's
-- LUASOCKET_IO_BUFFER), `nil, "closed"` at the end of the stream and `nil, "timeout"` at a timeout. What it adds:
-- TCP_NODELAY, as libpq and sqlx set, so that a small message is not held back. Linux only (struct sockaddr_in and the
-- constants are Linux's), and loopback only: it connects to 127.0.0.1 and refuses any other host.
--
-- pgmoon also requires LuaSocket's `mime` outside nginx (for the base64 of SCRAM-SHA-256 passwords, which the
-- bench server never asks for): `mime` below is its b64 and unb64.
local ffi = require("ffi")
local bit = require("bit")

ffi.cdef([[
typedef struct { uint16_t family; uint16_t port; uint8_t address[4]; uint8_t zero[8]; } bench_sockaddr_in;
typedef struct { long seconds; long microseconds; } bench_timeval;
int socket(int domain, int type, int protocol);
int connect(int fd, const bench_sockaddr_in *address, unsigned int length);
long send(int fd, const void *data, size_t length, int flags);
long recv(int fd, void *data, size_t length, int flags);
int setsockopt(int fd, int level, int name, const void *value, unsigned int length);
int close(int fd);
]])

local AF_INET, SOCK_STREAM = 2, 1
local SOL_SOCKET, SO_RCVTIMEO, SO_SNDTIMEO = 1, 20, 21
local IPPROTO_TCP, TCP_NODELAY = 6, 1
local MSG_NOSIGNAL = 0x4000
local EINTR, EAGAIN = 4, 11
local BLOCK = 8192

local Socket = {}
Socket.__index = Socket

local function option(fd, level, name, value, size)
	return ffi.C.setsockopt(fd, level, name, value, size) == 0
end

-- A timeout of `seconds` (nil: none) on reads and writes.
function Socket:settimeout(seconds)
	local timeout = ffi.new("bench_timeval", math.floor(seconds or 0), math.floor(((seconds or 0) % 1) * 1e6))
	option(self.fd, SOL_SOCKET, SO_RCVTIMEO, timeout, ffi.sizeof(timeout))
	option(self.fd, SOL_SOCKET, SO_SNDTIMEO, timeout, ffi.sizeof(timeout))
	return 1
end

function Socket:connect(host, port)
	if host ~= "127.0.0.1" then
		return nil, "only the loopback address 127.0.0.1 is allowed, not " .. tostring(host)
	end
	local number = tonumber(port)
	local address = ffi.new("bench_sockaddr_in")
	address.family = AF_INET
	address.port = bit.bor(bit.lshift(bit.band(number, 0xff), 8), bit.rshift(number, 8)) -- network byte order
	address.address[0], address.address[3] = 127, 1
	if ffi.C.connect(self.fd, address, ffi.sizeof(address)) ~= 0 then
		return nil, "connection refused"
	end
	option(self.fd, IPPROTO_TCP, TCP_NODELAY, ffi.new("int[1]", 1), 4)
	return 1
end

function Socket:send(data)
	local sent, size = 0, #data
	while sent < size do
		local n = tonumber(ffi.C.send(self.fd, ffi.cast("const char *", data) + sent, size - sent, MSG_NOSIGNAL))
		if n < 0 then
			local errno = ffi.errno()
			if errno ~= EINTR then
				return nil, errno == EAGAIN and "timeout" or "closed", sent
			end
		else
			sent = sent + n
		end
	end
	return size
end

-- `n` bytes, the way LuaSocket's `receive(n)` gives them: read from the socket in blocks, served from the buffer.
function Socket:receive(n)
	local buffer = self.buffer
	while #buffer - self.position + 1 < n do
		local got = tonumber(ffi.C.recv(self.fd, self.block, BLOCK, 0))
		if got < 0 then
			local errno = ffi.errno()
			if errno ~= EINTR then
				return nil, errno == EAGAIN and "timeout" or "closed"
			end
		elseif got == 0 then
			return nil, "closed"
		else
			buffer = string.sub(buffer, self.position) .. ffi.string(self.block, got)
			self.buffer, self.position = buffer, 1
		end
	end
	local from = self.position
	self.position = from + n
	return string.sub(buffer, from, from + n - 1)
end

function Socket:close()
	ffi.C.close(self.fd)
	return 1
end

local socket = {}

function socket.tcp()
	local fd = ffi.C.socket(AF_INET, SOCK_STREAM, 0)
	assert(fd >= 0, "socket() failed")
	return setmetatable({ fd = fd, buffer = "", position = 1, block = ffi.new("char[?]", BLOCK) }, Socket)
end

-- LuaSocket's mime.b64 and mime.unb64 (standard base64, with padding), as far as pgmoon uses them.
local ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
local mime = {}

function mime.b64(data)
	local out = {}
	for i = 1, #data, 3 do
		local a, b, c = string.byte(data, i, i + 2)
		local n = a * 65536 + (b or 0) * 256 + (c or 0)
		local chars = {}
		for k = 3, 0, -1 do
			local index = bit.band(bit.rshift(n, 6 * k), 63) + 1
			chars[#chars + 1] = string.sub(ALPHABET, index, index)
		end
		if not b then
			chars[3], chars[4] = "=", "="
		elseif not c then
			chars[4] = "="
		end
		out[#out + 1] = table.concat(chars)
	end
	return table.concat(out)
end

function mime.unb64(text)
	local out, n, count = {}, 0, 0
	for char in string.gmatch(text, "[A-Za-z0-9+/]") do
		n = n * 64 + (string.find(ALPHABET, char, 1, true) - 1)
		count = count + 1
		if count == 4 then
			out[#out + 1] = string.char(bit.rshift(n, 16), bit.band(bit.rshift(n, 8), 255), bit.band(n, 255))
			n, count = 0, 0
		end
	end
	if count > 1 then
		n = n * 64 ^ (4 - count)
		out[#out + 1] = string.sub(string.char(bit.rshift(n, 16), bit.band(bit.rshift(n, 8), 255), bit.band(n, 255)), 1, count - 1)
	end
	return table.concat(out)
end

socket.mime = mime

return socket
