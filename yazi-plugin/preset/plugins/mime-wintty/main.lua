-- MIME type detection with terminal emulator fallback
-- Designed for wintty (https://github.com/deblasis/wintty)
--
-- Strategy:
--   1. Try `file` command first (proven, reliable)
--   2. If `file` is not available, try OSC 7771 escape sequence
--   3. If terminal doesn't respond, mark as null/file1-not-found
--
-- Protocol (OSC 7771):
--   Request:     ESC ] 7771 ; <path> BEL
--   Response:    ESC ] 7771 ; <mime-type> BEL   (success)
--   Denial:      ESC ] 7771 ; BEL               (denied/unsupported)
--   No response:                                 (terminal doesn't support it)

local M = {}

local OSC_PREFIX = "\x1b]7771;"
local TERMINATOR = "\x07"

-- Cached state for OSC 7771 support
local osc_supported = nil

--- Check if `file` command is available
--- @return boolean
function M.has_file_cmd()
	local bin = os.getenv("YAZI_FILE_ONE") or "file"
	local child = Command(bin):arg("--version"):stdout(Command.PIPED):stderr(Command.PIPED):spawn()
	if not child then
		return false
	end
	local output = child:wait_with_output()
	return output and output.status.code == 0
end

--- Probe whether the terminal supports OSC 7771.
--- @return boolean
function M.is_osc_supported()
	if osc_supported ~= nil then
		return osc_supported
	end

	local seq = OSC_PREFIX .. "\x00" .. TERMINATOR
	local ok, resp = pcall(ya.query_terminal, seq, 100, TERMINATOR)

	osc_supported = ok and resp ~= nil
	return osc_supported
end

--- Query the terminal for MIME type via OSC 7771
--- @param path string
--- @param timeout number ms (default: 200)
--- @return string|nil mime
function M.query_mime_osc(path, timeout)
	timeout = timeout or 200
	local seq = OSC_PREFIX .. path .. TERMINATOR

	local ok, response = pcall(ya.query_terminal, seq, timeout, TERMINATOR)
	if not ok or not response then
		return nil
	end

	local mime = response:match("\x1b%]7771;([%w/%-.+]+)\x07")
	if mime and mime ~= "" then
		return mime
	end
	return nil
end

--- Batch query MIME types via OSC 7771
--- @param files table
--- @param timeout number ms per file (default: 100)
--- @return table updates, boolean went_away
function M.batch_query_osc(files, timeout)
	timeout = timeout or 100
	local updates = {}
	local failures = 0

	for _, file in ipairs(files) do
		local path = file.cache and tostring(file.cache) or tostring(file.path)
		local url = file.cache and tostring(file.url) or path
		local mime = M.query_mime_osc(path, timeout)
		if mime then
			updates[url] = mime
			failures = 0
		else
			failures = failures + 1
			if failures >= 2 then
				return updates, true
			end
		end
	end

	return updates, false
end

--- Try `file` command (delegates to mime.local)
--- @return any result from mime.local
function M.try_file(job)
	local mime_local = require("mime.local")
	return mime_local:fetch(job)
end

--- Try OSC 7771 for all files, falling back to null on failure
--- @return table state
function M.try_osc(job)
	local updates, went_away = M.batch_query_osc(job.files)

	if went_away then
		osc_supported = false
	end

	-- Mark unresolved files as null/file1-not-found (same as mime.local does)
	for _, file in ipairs(job.files) do
		local url = file.cache and tostring(file.url) or tostring(file.path)
		if not updates[url] then
			updates[url] = "null/file1-not-found"
		end
	end

	if next(updates) then
		ya.emit("update_mimes", { updates = updates })
	end

	return true
end

function M:fetch(job)
	-- 1. Try `file` first
	if M.has_file_cmd() then
		return M.try_file(job)
	end

	-- 2. `file` not available — try OSC 7771
	if M.is_osc_supported() then
		return M.try_osc(job)
	end

	-- 3. Nothing works — mark all as null
	local updates = {}
	for _, file in ipairs(job.files) do
		local url = file.cache and tostring(file.url) or tostring(file.path)
		updates[url] = "null/file1-not-found"
	end
	ya.emit("update_mimes", { updates = updates })
	return true
end

return M
