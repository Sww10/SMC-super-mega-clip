//! Game naming: a clip is filed under the game's name; everyday programs are just "Desktop", so
//! the game list only ever shows games.

pub const DESKTOP: &str = "Desktop";

/// Programs that are never games. Matched at the START of the name, followed by a non-alphanumeric.
const NON_GAMES: &[&str] = &[
    "claude", "chatgpt", "openai", "gemini", "copilot", "chrome", "chromium", "firefox", "msedge",
    "microsoft edge", "brave", "opera", "vivaldi", "discord", "spotify", "telegram", "whatsapp",
    "slack", "teams", "zoom", "skype", "outlook", "thunderbird", "snippingtool", "snipping tool",
    "screenclip", "sharex", "lightshot", "obs", "obs64", "obs studio", "streamlabs", "nvidia",
    "geforce", "nvcontainer", "shadowplay", "radeon", "eartrumpet", "explorer", "file explorer",
    "taskmgr", "task manager", "systemsettings", "control panel", "cmd", "powershell",
    "windowsterminal", "vscode", "visual studio", "devenv", "pycharm", "androidstudio",
    "android studio", "sublime", "notepad", "python", "pythonw", "github", "winword", "excel",
    "powerpoint", "onenote", "notion", "obsidian", "photoshop", "illustrator", "premiere",
    "aftereffects", "davinci", "figma", "canva", "mspaint", "vlc", "mpc-hc", "potplayer",
    "netflix", "youtube", "tiktok", "instagram", "twitter", "facebook", "reddit", "anydesk",
    "teamviewer", "onedrive", "dropbox", "winrar", "7zip", "clipchamp", "steam", "steamwebhelper",
    "epicgameslauncher", "epic games launcher", "battle.net", "origin", "ubisoft connect",
    "gog galaxy", "smc", "clipvault", "super mega clip", "desktop", "general", "other", "replay",
    "imported", "clips",
    // development
    "antigravity", "windsurf", "cursor ai", "intellij", "webstorm", "rustrover", "eclipse", "android emulator", "docker",
    "postman", "unity hub", "unity editor", "unreal editor", "roblox studio", "godot", "lm studio", "ollama", "perplexity",
    // pictures, video and sound
    "blender", "audacity", "fl studio", "ableton", "capcut", "filmora", "handbrake", "vegas pro", "kdenlive", "shotcut",
    "lightroom", "gimp", "krita", "bandicam", "outplayed", "overwolf", "voicemod", "voicemeeter", "soundpad", "itunes",
    "apple music", "windows media player", "screen recorder", "screen recording",
    // tools
    "ultimatecrosshair", "ultimate crosshair", "crosshair x", "crosshairx", "wallpaper engine", "lively wallpaper", "rainmeter",
    "hwinfo", "hwinfo64", "msi afterburner", "rivatuner", "cpu-z", "gpu-z", "logitech", "lghub", "razer synapse", "razer cortex",
    "corsair", "icue", "armoury crate", "steelseries", "nvidia overlay", "rustdesk", "parsec", "adobe", "acrobat", "qbittorrent",
    "utorrent", "virtualbox", "vmware", "cheat engine", "wemod", "curseforge", "phone link", "microsoft store", "microsoft teams",
    "microsoft word", "pickerhost", "picker host", "applicationframehost", "searchhost", "lockapp", "riot client", "ea app",
];

/// Names that are a program or an everyday folder only when nothing follows: "Code" is an editor,
/// "Code Vein" a game.
const EXACT: &[&str] = &[
    "code", "cursor", "zed", "rider", "unity", "node", "java", "word", "paint", "photos", "camera", "calculator", "settings",
    "signal", "messenger", "twitch", "action!", "medal",
];

/// Folders that say nothing about what is in them.
const FOLDERS: &[&str] = &[
    "edit", "edits", "edited", "editing", "download", "downloads", "import", "imports", "video", "videos", "my video",
    "my videos", "recording", "recordings", "record", "records", "recorded", "capture", "captures", "clip", "movies", "media",
    "files", "temp", "tmp", "new folder", "misc", "untitled", "my clips", "game clips", "highlights", "screenshots", "pictures",
    "documents", "music", "backup", "exports", "export", "output", "render", "renders", "obs recordings", "desktop",
];

/// A last word that gives a program away: "Some Crosshair Overlay", "Arduino IDE".
const KINDS: &[&str] = &["ide", "launcher", "overlay", "editor", "installer", "uninstaller", "setup", "browser", "converter", "recorder", "updater", "downloader"];

/// Executable stem -> proper title for games whose file name is unreadable.
const KNOWN: &[(&str, &str)] = &[
    ("fivem", "FiveM"), ("gtaprocess", "FiveM"), ("gta5", "Grand Theft Auto V"),
    ("gta5_enhanced", "Grand Theft Auto V"), ("playgtav", "Grand Theft Auto V"),
    ("rdr2", "Red Dead Redemption 2"), ("valorant", "VALORANT"), ("valorant-win64-shipping", "VALORANT"),
    ("cs2", "Counter-Strike 2"), ("csgo", "Counter-Strike"), ("fortniteclient-win64-shipping", "Fortnite"),
    ("fortnite", "Fortnite"), ("r5apex", "Apex Legends"), ("r5apex_dx12", "Apex Legends"),
    ("overwatch", "Overwatch 2"), ("cod", "Call of Duty"), ("blackops6", "Call of Duty"),
    ("modernwarfare", "Call of Duty"), ("rocketleague", "Rocket League"), ("tslgame", "PUBG"),
    ("league of legends", "League of Legends"), ("javaw", "Minecraft"), ("minecraft.windows", "Minecraft"),
    ("minecraft", "Minecraft"), ("eldenring", "Elden Ring"), ("nightreign", "Elden Ring Nightreign"),
    ("rustclient", "Rust"), ("discovery", "THE FINALS"), ("marvel-win64-shipping", "Marvel Rivals"),
    ("pioneergame", "ARC Raiders"), ("escapefromtarkov", "Escape from Tarkov"),
    ("escapefromtarkov_be", "Escape from Tarkov"), ("helldivers2", "Helldivers 2"),
    ("bf2042", "Battlefield 2042"), ("bf1", "Battlefield 1"), ("bfv", "Battlefield V"),
    ("bf4", "Battlefield 4"), ("aces", "War Thunder"), ("robloxplayerbeta", "Roblox"),
    ("genshinimpact", "Genshin Impact"), ("starrail", "Honkai Star Rail"),
    ("client-win64-shipping", "Wuthering Waves"), ("zenlesszonezero", "Zenless Zone Zero"),
    ("dota2", "Dota 2"), ("deadlock", "Deadlock"), ("palworld-win64-shipping", "Palworld"),
    ("cyberpunk2077", "Cyberpunk 2077"), ("fc26", "EA SPORTS FC 26"), ("fc25", "EA SPORTS FC 25"),
    ("fc24", "EA SPORTS FC 24"), ("fifa23", "FIFA 23"),
    ("deadbydaylight-win64-shipping", "Dead by Daylight"), ("rainbowsix", "Rainbow Six Siege"),
    ("rainbowsix_vulkan", "Rainbow Six Siege"), ("rainbowsix_be", "Rainbow Six Siege"),
    ("destiny2", "Destiny 2"), ("warframe.x64", "Warframe"), ("bg3", "Baldur's Gate 3"),
    ("bg3_dx11", "Baldur's Gate 3"), ("bdo", "Black Desert"), ("blackdesert64", "Black Desert"),
    ("pathofexile", "Path of Exile"), ("pathofexilesteam", "Path of Exile"),
    ("pathofexile2", "Path of Exile 2"), ("deltaforceclient-win64-shipping", "Delta Force"),
    ("uagame", "Arena Breakout Infinite"), ("b1-win64-shipping", "Black Myth Wukong"),
    ("polaris-win64-shipping", "Tekken 8"), ("streetfighter6", "Street Fighter 6"),
    ("forzahorizon5", "Forza Horizon 5"), ("assettocorsa", "Assetto Corsa"), ("acs", "Assetto Corsa"),
    ("beamng.drive.x64", "BeamNG.drive"), ("phasmophobia", "Phasmophobia"),
    ("lethal company", "Lethal Company"), ("repo", "R.E.P.O."), ("schedule i", "Schedule I"),
    ("sotgame", "Sea of Thieves"), ("dayz_x64", "DayZ"), ("arma3_x64", "Arma 3"), ("squadgame", "Squad"),
    ("terraria", "Terraria"), ("stardew valley", "Stardew Valley"), ("witcher3", "The Witcher 3"),
    ("hogwartslegacy", "Hogwarts Legacy"), ("haloinfinite", "Halo Infinite"), ("wow", "World of Warcraft"),
    ("ffxiv_dx11", "Final Fantasy XIV"), ("overcooked2", "Overcooked 2"), ("it takes two", "It Takes Two"),
    ("splitfiction", "Split Fiction"), ("fragpunk", "FragPunk"), ("spectre", "Spectre Divide"),
    ("strinova", "Strinova"), ("once_human", "Once Human"), ("leagueoflegends", "League of Legends"),
];

/// Launchers, overlays and helpers that sit on top of games or fill the screen, never the game itself.
const HELPERS: &[&str] = &[
    "applicationframehost", "arc", "battlenet", "brave", "chrome", "clipvault",
    "clipvault overlay", "cmd", "code", "conhost", "discord", "discordcanary",
    "discordptb", "dllhost", "dwm", "eaapp", "eadesktop", "epicgameslauncher",
    "explorer", "ffmpeg", "ffprobe", "firefox", "galaxyclient", "gamebar",
    "gamebarftserver", "lockapp", "medal", "mpc-be64", "mpc-hc", "mpc-hc64",
    "mpv", "msedge", "msiafterburner", "nvcontainer", "nvidia overlay", "nvidia share",
    "obs", "obs32", "obs64", "opera", "operagx", "overwolf",
    "overwolfbrowser", "playnite", "potplayermini64", "powershell", "pwsh", "python",
    "pythonw", "riotclientservices", "riotclientux", "rtss", "runtimebroker", "searchhost",
    "shellexperiencehost", "smartscreen", "smc", "smc - super mega clip", "spotify", "startmenuexperiencehost",
    "steam", "steamwebhelper", "steelseriesengine3core", "steelseriesgg", "steelseriessonar", "svchost",
    "taskmgr", "textinputhost", "ubisoftconnect", "ultimatecrosshairoverlay", "ultimatecrosshairpro", "upc",
    "vesktop", "vivaldi", "vlc", "wallpaper32", "wallpaper64", "widgets",
    "windowsterminal",
];

/// Window classes used by game engines.
const ENGINES: &[&str] = &[
    "unrealwindow", "unitywndclass", "grcwindow", "valve001", "launchunrealuwindowsclient", "cryengine",
    "sdl_app", "glfw30", "riotwindowclass", "fivem",
];

/// Endings that say how a game was built, not what it is called.
const SUFFIXES: &[&str] = &[
    "-win64-shipping", "_win64_shipping", "-win32-shipping", "_dx11", "_dx12", "_be", "_vulkan", "_x64",
];

fn known(stem: &str) -> Option<&'static str> {
    let find = |k: &str| KNOWN.iter().find(|(n, _)| *n == k).map(|(_, t)| *t);
    if stem.contains("gtaprocess") || stem.contains("fivem") {
        return Some("FiveM"); // "FiveM_b3258_GTAProcess"
    }
    find(stem).or_else(|| SUFFIXES.iter().find_map(|e| stem.strip_suffix(e)).and_then(find))
}

/// Is this window a game, and what is it called? Known games always count; an unknown program
/// only if a game engine made its window or it fills the screen.
pub fn identify(exe: &str, class: &str, title: &str, fullscreen: bool) -> Option<String> {
    let low = exe.trim().to_lowercase();
    let stem = low.strip_suffix(".exe").unwrap_or(&low);
    if stem.is_empty() || HELPERS.contains(&stem) {
        return None;
    }
    // Java runs many things; only its Minecraft window is a game.
    if stem == "javaw" && !title.to_lowercase().contains("minecraft") {
        return None;
    }
    if let Some(name) = known(stem) {
        return Some(name.to_string());
    }
    if is_non_game(stem) || !(fullscreen || ENGINES.contains(&class.to_lowercase().as_str())) {
        return None;
    }
    // The window title usually reads better than the file name: "Hades II - DX12" -> "Hades II".
    let end = [" - ", " | ", " \u{2013} ", " \u{2014} "].iter().filter_map(|sep| title.find(sep)).min();
    let head = title[..end.unwrap_or(title.len())].trim();
    let name = if (3..=36).contains(&head.chars().count()) { head.to_string() } else { pretty(exe) };
    (!is_non_game(&name)).then_some(name)
}

pub fn is_non_game(name: &str) -> bool {
    let low = name.trim().to_lowercase();
    if low.is_empty() {
        return true;
    }
    if KNOWN.iter().any(|(_, t)| t.to_lowercase() == low) {
        return false;
    }
    let begins = NON_GAMES.iter().any(|p| {
        low.strip_prefix(p).is_some_and(|rest| rest.chars().next().is_none_or(|c| !c.is_ascii_alphanumeric()))
    });
    let last = low.split_whitespace().next_back().unwrap_or("");
    begins
        || EXACT.contains(&low.as_str())
        || HELPERS.contains(&low.as_str())
        || KINDS.contains(&last)
        || low.ends_with("overlay")
        || says_nothing(&low)
}

/// Not even the name of a program: "Downloads", "2026-10".
pub fn says_nothing(folder: &str) -> bool {
    let low = folder.trim().to_lowercase();
    // "2048" and "1942" are games, "2026 10" and "2026-10-02" are not.
    let date = low.len() > 5 && low.starts_with("20") && low.chars().all(|c| c.is_ascii_digit() || " -_.".contains(c));
    low.is_empty() || date || FOLDERS.contains(&low.as_str()) || low == "general" || low == "other"
}

/// "valorant-win64-shipping.exe" -> "VALORANT"; "some_cool_game.exe" -> "Some Cool Game".
pub fn pretty(raw: &str) -> String {
    let stem = raw.trim().trim_end_matches(".exe").trim_end_matches(".EXE");
    let key = stem.to_lowercase();
    if let Some(t) = known(&key) {
        return t.to_string();
    }
    let spaced: String = stem.chars().map(|c| if c == '_' || c == '-' { ' ' } else { c }).collect();
    spaced
        .split_whitespace()
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The name a clip is filed under: the pretty game title, or "Desktop" for everyday programs.
pub fn clip_name(raw: &str) -> String {
    let p = pretty(raw);
    if is_non_game(&p) { DESKTOP.to_string() } else { p }
}

/// Where the clips of a folder are listed. What the user said about a name counts more than what SMC thinks.
pub fn listed_under(folder: &str, not_games: &[String], games: &[String]) -> String {
    let p = pretty(folder);
    let said = |list: &[String]| list.iter().any(|n| n.to_lowercase() == p.to_lowercase());
    if said(not_games) || (is_non_game(&p) && !said(games)) { DESKTOP.to_string() } else { p }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_programs_are_listed_under_desktop() {
        let none = [];
        for n in [
            "UltimateCrosshairOverlay", "Downloads", "Imports", "edit", "2026-10", "NVIDIA Overlay", "PickerHost",
            "- Antigravity IDE - Launch_ClipVault.vbs", "SnippingTool", "claude", "OBS", "Code",
        ] {
            assert_eq!(listed_under(n, &none, &none), DESKTOP, "{n}");
        }
        for n in ["Machine Party", "ROB RUN", "Roblox", "Cuphead", "Pummel Party", "Code Vein", "2048", "Fortnite"] {
            assert_eq!(listed_under(n, &none, &none), n);
        }
        assert_eq!(listed_under("FiveM_Chicken_Cutter", &none, &none), "FiveM");
        assert_eq!(listed_under("ROB RUN", &["Rob Run".into()], &none), DESKTOP, "the user knows better");
        assert_eq!(listed_under("Claude", &none, &["claude".into()]), "Claude");
    }

    #[test]
    fn everyday_programs_become_desktop() {
        for n in ["Claude", "chrome.exe", "Discord", "Spotify", "obs64.exe", "Steam", "explorer"] {
            assert_eq!(clip_name(n), DESKTOP, "{n}");
        }
        assert_eq!(clip_name(""), DESKTOP);
    }

    #[test]
    fn games_keep_their_names() {
        assert_eq!(clip_name("valorant-win64-shipping.exe"), "VALORANT");
        assert_eq!(clip_name("FiveM"), "FiveM");
        assert_eq!(clip_name("some_cool_game.exe"), "Some Cool Game");
    }

    #[test]
    fn prefix_match_needs_a_word_boundary() {
        assert!(is_non_game("Claude Code"));
        assert!(!is_non_game("Obsession Game")); // starts with "obs" but is a different word
        assert!(!is_non_game("Originals")); // not "origin" + boundary
        assert!(is_non_game("steam"));
    }

    #[test]
    fn windows_are_recognised() {
        let id = |exe, class, title, full| identify(exe, class, title, full);
        assert_eq!(id("FiveM_b3258_GTAProcess.exe", "grcWindow", "x", false).as_deref(), Some("FiveM"));
        assert_eq!(id("r5apex_dx12.exe", "Respawn001", "Apex", false).as_deref(), Some("Apex Legends"));
        assert_eq!(id("Hades2.exe", "SDL_app", "Hades II - DX12", false).as_deref(), Some("Hades II"));
        assert_eq!(id("tiny.exe", "Own", "", true).as_deref(), Some("Tiny"));
        assert_eq!(id("tiny.exe", "Own", "Tiny", false), None, "an unknown program in a normal window");
        assert_eq!(id("chrome.exe", "Chrome_WidgetWin_1", "Video", true), None, "a fullscreen browser");
        assert_eq!(id("javaw.exe", "GLFW30", "Minecraft 1.21", false).as_deref(), Some("Minecraft"));
        assert_eq!(id("javaw.exe", "SunAwtFrame", "Some tool", true), None);
        assert_eq!(id("smc.exe", "Window Class", "SMC", true), None);
        assert_eq!(id("", "", "", true), None);
    }
}
