-- ClipVault Overlay - OBS Studio Bridge Script (LuaJIT)
-- Uses OBS Game Capture hook detection + active window fallback (inspired by Smart Replay Mover).

local obs = obslua
local ffi_ok, ffi = pcall(require, "ffi")

local enable_bridge = true
local ignore_obs_window = true
local custom_event_file = ""
local recording_session_game = nil
local last_real_game = nil
local last_real_game_time = 0

local IGNORE_SET = {
    ["obs64"] = true, ["obs32"] = true, ["obs"] = true,
    ["python"] = true, ["pythonw"] = true, ["clipvault"] = true, ["clipvault overlay"] = true, ["smc"] = true, ["smc - super mega clip"] = true,
    ["mpc-hc64"] = true, ["mpc-hc"] = true, ["mpc-be64"] = true,
    ["potplayermini64"] = true, ["vlc"] = true,
    ["discord"] = true, ["chrome"] = true, ["msedge"] = true, ["firefox"] = true,
    ["brave"] = true, ["opera"] = true, ["operagx"] = true, ["spotify"] = true,
    ["explorer"] = true, ["shellexperiencehost"] = true,
    ["searchhost"] = true, ["applicationframehost"] = true,
    ["nvidia overlay"] = true, ["nvcontainer"] = true, ["dwm"] = true,
    ["cmd"] = true, ["powershell"] = true, ["windowsterminal"] = true,
}

if ffi_ok then
    pcall(ffi.cdef, [[
        typedef void* HWND;
        typedef unsigned long DWORD;
        HWND GetForegroundWindow(void);
        int GetWindowTextA(HWND hWnd, char* lpString, int nMaxCount);
        DWORD GetWindowThreadProcessId(HWND hWnd, DWORD* lpdwProcessId);
        void* OpenProcess(DWORD dwDesiredAccess, int bInheritHandle, DWORD dwProcessId);
        int CloseHandle(void* hObject);
        DWORD K32GetModuleBaseNameA(void* hProcess, void* hModule, char* lpBaseName, DWORD nSize);
    ]])
end

local function json_escape(str)
    if not str then return "" end
    str = tostring(str)
    str = str:gsub("\\", "\\\\")
    str = str:gsub('"', '\\"')
    str = str:gsub("\n", "\\n")
    str = str:gsub("\r", "\\r")
    str = str:gsub("\t", "\\t")
    return str
end

local function get_event_file_path()
    if custom_event_file ~= nil and custom_event_file ~= "" then
        return custom_event_file
    end
    local temp_dir = os.getenv("TEMP") or os.getenv("TMP") or "."
    return temp_dir .. "\\clipvault_events.jsonl"
end

local function sanitize_name(name)
    if not name or name == "" then return "Desktop" end
    local clean = name:gsub('[\\/:*?"<>|]', " ")
    clean = clean:gsub("%s+", " "):gsub("^%s+", ""):gsub("%s+$", "")
    if #clean > 48 then clean = clean:sub(1, 48):gsub("%s+$", "") end
    return (clean ~= "" and clean) or "Desktop"
end

-- Check OBS Game Capture sources first (works even when Alt-Tabbed to Discord/OBS)
local function get_hooked_game_name()
    local sources = obs.obs_enum_sources()
    if not sources then return nil end
    local detected = nil
    for _, source in ipairs(sources) do
        local sid = obs.obs_source_get_id(source)
        if sid == "game_capture" then
            local ph = obs.obs_source_get_proc_handler(source)
            if ph then
                local cd = obs.calldata_create()
                if obs.proc_handler_call(ph, "get_hooked", cd) then
                    if obs.calldata_bool(cd, "hooked") then
                        local exe = obs.calldata_string(cd, "executable")
                        local title = obs.calldata_string(cd, "title")
                        if exe and exe ~= "" then
                            local base = exe:gsub("%.exe$", ""):gsub("%.EXE$", "")
                            if not IGNORE_SET[base:lower()] then
                                detected = sanitize_name(title ~= "" and title or base)
                            end
                        end
                    end
                end
                obs.calldata_destroy(cd)
            end
        end
        if detected then break end
    end
    obs.source_list_release(sources)
    return detected
end

local function get_active_window_title()
    local hooked = get_hooked_game_name()
    if hooked then return hooked end

    if not ffi_ok then return "Desktop" end
    local ok, result = pcall(function()
        local hwnd = ffi.C.GetForegroundWindow()
        if hwnd == nil then return "Desktop" end
        local pid = ffi.new("DWORD[1]")
        ffi.C.GetWindowThreadProcessId(hwnd, pid)
        if pid[0] ~= 0 then
            local hp = ffi.C.OpenProcess(0x0410, 0, pid[0])
            if hp ~= nil then
                local pbuf = ffi.new("char[128]")
                local plen = ffi.C.K32GetModuleBaseNameA(hp, nil, pbuf, 128)
                ffi.C.CloseHandle(hp)
                if plen > 0 then
                    local base = ffi.string(pbuf, plen):gsub("%.exe$", ""):gsub("%.EXE$", "")
                    if IGNORE_SET[base:lower()] then
                        return "Desktop"
                    end
                    return base
                end
            end
        end
        local buf = ffi.new("char[256]")
        local len = ffi.C.GetWindowTextA(hwnd, buf, 256)
        if len <= 0 then return "Desktop" end
        return ffi.string(buf, len)
    end)
    if ok and result then
        local lower = result:lower()
        if ignore_obs_window and (lower:find("^obs ") or lower:find("obs studio")) then
            return "OBS"
        end
        return sanitize_name(result)
    end
    return "Desktop"
end

local function get_best_game_name(prefer_session)
    local cur = get_active_window_title()
    if cur and cur ~= "Desktop" and cur ~= "OBS" then
        last_real_game = cur
        last_real_game_time = os.time()
        return cur
    end
    if prefer_session and recording_session_game and recording_session_game ~= "Desktop" then
        return recording_session_game
    end
    if last_real_game and (os.time() - last_real_game_time) <= 180 then
        return last_real_game
    end
    return "Desktop"
end

local function emit_event(event_name, file_path, forced_game)
    if not enable_bridge then return end
    local out_path = get_event_file_path()
    local game_name = forced_game or get_best_game_name(false)
    local line = string.format(
        '{"event":"%s","path":"%s","game":"%s","timestamp":%d}\n',
        json_escape(event_name),
        json_escape(file_path or ""),
        json_escape(game_name),
        os.time()
    )
    local f = io.open(out_path, "a")
    if f then
        f:write(line)
        f:close()
    end
end

local function poll_active_game_tick()
    if not enable_bridge then return end
    local g = get_active_window_title()
    if g and g ~= "Desktop" and g ~= "OBS" then
        last_real_game = g
        last_real_game_time = os.time()
        if not recording_session_game then
            recording_session_game = g
        end
    end
end

local function on_frontend_event(event)
    if event == obs.OBS_FRONTEND_EVENT_REPLAY_BUFFER_SAVED then
        emit_event("replay_saved", obs.obs_frontend_get_last_replay(), get_best_game_name(false))
    elseif event == obs.OBS_FRONTEND_EVENT_RECORDING_STARTED then
        local g = get_best_game_name(false)
        recording_session_game = (g ~= "Desktop") and g or nil
        emit_event("recording_started", "", g)
    elseif event == obs.OBS_FRONTEND_EVENT_RECORDING_STOPPED then
        local g = get_best_game_name(true)
        recording_session_game = nil
        emit_event("recording_stopped", obs.obs_frontend_get_last_recording(), g)
    elseif event == obs.OBS_FRONTEND_EVENT_REPLAY_BUFFER_STARTED then
        emit_event("replay_started", "", "Desktop")
    elseif event == obs.OBS_FRONTEND_EVENT_REPLAY_BUFFER_STOPPED then
        emit_event("replay_stopped", "", "Desktop")
    end
end

function script_description()
    return [[
<h3>ClipVault Overlay - OBS Bridge</h3>
<p>يربط OBS Studio مع واجهة ClipVault Overlay، ويدعم اكتشاف اللعبة من Game Capture حتى مع Alt+Tab.</p>
<p>ملاحظة: إذا كنت تستخدم Smart_Replay_Mover.lua، فالبرنامج يراقب مجلد المقاطع تلقائياً ويعمل معه بسلاسة.</p>
]]
end

function script_properties()
    local props = obs.obs_properties_create()
    obs.obs_properties_add_bool(props, "enable_bridge", "تفعيل الربط مع ClipVault Overlay")
    obs.obs_properties_add_bool(props, "ignore_obs_window", "تجاهل نافذة OBS عند عدم وجود لعبة")
    obs.obs_properties_add_text(props, "custom_event_file", "مسار ملف الأحداث (اختياري)", obs.OBS_TEXT_DEFAULT)
    return props
end

function script_defaults(settings)
    obs.obs_data_set_default_bool(settings, "enable_bridge", true)
    obs.obs_data_set_default_bool(settings, "ignore_obs_window", true)
    obs.obs_data_set_default_string(settings, "custom_event_file", "")
end

function script_update(settings)
    enable_bridge = obs.obs_data_get_bool(settings, "enable_bridge")
    ignore_obs_window = obs.obs_data_get_bool(settings, "ignore_obs_window")
    custom_event_file = obs.obs_data_get_string(settings, "custom_event_file")
end

function script_load(settings)
    script_update(settings)
    obs.obs_frontend_add_event_callback(on_frontend_event)
    obs.timer_add(poll_active_game_tick, 2000)
end

function script_unload()
    obs.timer_remove(poll_active_game_tick)
end
