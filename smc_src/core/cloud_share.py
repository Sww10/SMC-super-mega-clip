"""Google Drive OAuth2 organized uploader + Google Drive Desktop sync helper."""

from __future__ import annotations

import http.server
import json
import shutil
import secrets
import socketserver
import string
import threading
import time
import urllib.parse
import webbrowser
from pathlib import Path
from typing import Callable

import requests

from config import APP_DIR, BUNDLE_DIR, DATA_DIR

GDRIVE_CLIENT_FILE = DATA_DIR / "gdrive_client.json"
GDRIVE_TOKEN_FILE = DATA_DIR / "gdrive_token.json"
GDRIVE_SCOPE = "https://www.googleapis.com/auth/drive.file"


def detect_google_drive_desktop_dir() -> str:
    """Detect Google Drive for Desktop local 'My Drive' folder if installed."""
    for letter in string.ascii_uppercase:
        for sub in ("My Drive", "ملفاتي"):
            p = Path(f"{letter}:\\{sub}")
            if p.is_dir():
                return str(p)
    home = Path.home()
    for name in ("Google Drive", "My Drive"):
        p = home / name
        if p.is_dir():
            return str(p)
    return ""


def sync_clip_to_local_drive(
    file_path: Path, game_name: str, local_drive_root: str, folder_name: str = "SMC"
) -> tuple[bool, str]:
    """Copy a clip into local Google Drive Desktop folder (<My Drive>/SMC/<Game>/)."""
    root = Path(local_drive_root)
    if not root.is_dir():
        return False, "Google Drive folder not found"
    safe_game = "".join(c for c in (game_name or "General") if c not in '\\/:*?"<>|').strip() or "General"
    dest_dir = root / (folder_name or "SMC") / safe_game
    dest_dir.mkdir(parents=True, exist_ok=True)
    dest = dest_dir / file_path.name
    try:
        shutil.copy2(file_path, dest)
        return True, str(dest)
    except Exception as exc:
        return False, str(exc)


class GoogleDriveClient:
    """Google Drive API v3 OAuth2 client using browser loopback sign-in."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._client_id = ""
        self._client_secret = ""
        self._tokens: dict = {}
        self._folder_cache: dict[str, str] = {}
        self._load()

    def _load(self) -> None:
        DATA_DIR.mkdir(parents=True, exist_ok=True)
        for cand in (
            GDRIVE_CLIENT_FILE,
            APP_DIR / "gdrive_client.json",
            BUNDLE_DIR / "gdrive_client.json",
            DATA_DIR / "credentials.json",
            APP_DIR / "credentials.json",
        ):
            if cand.is_file():
                try:
                    raw = json.loads(cand.read_text(encoding="utf-8"))
                    cfg = raw.get("installed") or raw.get("web") or raw
                    cid = str(cfg.get("client_id", "")).strip()
                    csec = str(cfg.get("client_secret", "")).strip()
                    if cid and csec:
                        self._client_id = cid
                        self._client_secret = csec
                        break
                except Exception:
                    pass

        if GDRIVE_TOKEN_FILE.is_file():
            try:
                self._tokens = json.loads(GDRIVE_TOKEN_FILE.read_text(encoding="utf-8"))
            except Exception:
                self._tokens = {}

    def has_oauth_client(self) -> bool:
        return bool(self._client_id and self._client_secret)

    def save_client_credentials(self, client_id: str, client_secret: str) -> None:
        self._client_id = client_id.strip()
        self._client_secret = client_secret.strip()
        DATA_DIR.mkdir(parents=True, exist_ok=True)
        GDRIVE_CLIENT_FILE.write_text(
            json.dumps(
                {
                    "installed": {
                        "client_id": self._client_id,
                        "client_secret": self._client_secret,
                    }
                },
                indent=2,
            ),
            encoding="utf-8",
        )

    def import_credentials_json(self, json_path: Path) -> tuple[bool, str]:
        try:
            raw = json.loads(json_path.read_text(encoding="utf-8"))
            cfg = raw.get("installed") or raw.get("web") or raw
            cid = str(cfg.get("client_id", "")).strip()
            csec = str(cfg.get("client_secret", "")).strip()
            if not cid or not csec:
                return False, "Invalid credentials.json (missing client_id / client_secret)"
            self.save_client_credentials(cid, csec)
            return True, "Credentials imported! Now click 'Sign in with Google'."
        except Exception as exc:
            return False, str(exc)

    def get_client_ids(self) -> tuple[str, str]:
        return self._client_id, self._client_secret

    def is_connected(self) -> bool:
        return bool(self._tokens.get("refresh_token") or self._tokens.get("access_token"))

    def disconnect(self) -> None:
        self._tokens = {}
        self._folder_cache.clear()
        GDRIVE_TOKEN_FILE.unlink(missing_ok=True)

    def get_account_email(self) -> str:
        if not self.is_connected():
            return ""
        cached = self._tokens.get("email", "")
        if cached:
            return cached
        token = self._ensure_access_token()
        if not token:
            return ""
        try:
            r = requests.get(
                "https://www.googleapis.com/drive/v3/about?fields=user(emailAddress,displayName)",
                headers={"Authorization": f"Bearer {token}"},
                timeout=8,
            )
            if r.ok:
                u = r.json().get("user", {})
                email = u.get("emailAddress") or u.get("displayName") or "Google Drive Connected"
                self._tokens["email"] = email
                self._save_tokens()
                return email
        except Exception:
            pass
        return "Google Drive Connected"

    def _save_tokens(self) -> None:
        DATA_DIR.mkdir(parents=True, exist_ok=True)
        GDRIVE_TOKEN_FILE.write_text(json.dumps(self._tokens, indent=2), encoding="utf-8")

    def _ensure_access_token(self) -> str | None:
        with self._lock:
            now = time.time()
            acc = self._tokens.get("access_token")
            exp = float(self._tokens.get("expires_at", 0))
            if acc and now < exp - 60:
                return acc

            refresh = self._tokens.get("refresh_token")
            if not refresh or not self._client_id or not self._client_secret:
                return None

            try:
                r = requests.post(
                    "https://oauth2.googleapis.com/token",
                    data={
                        "client_id": self._client_id,
                        "client_secret": self._client_secret,
                        "refresh_token": refresh,
                        "grant_type": "refresh_token",
                    },
                    timeout=12,
                )
                if not r.ok:
                    return None
                data = r.json()
                self._tokens["access_token"] = data["access_token"]
                self._tokens["expires_at"] = time.time() + int(data.get("expires_in", 3600))
                self._save_tokens()
                return self._tokens["access_token"]
            except Exception:
                return None

    def connect_interactive(self) -> tuple[bool, str]:
        """Open Google Sign-In in the user's browser and link their Google Drive automatically."""
        if not self._client_id or not self._client_secret:
            return False, "NEEDS_OAUTH_CONFIG"

        auth_result: dict = {}
        state = secrets.token_urlsafe(16)
        done_evt = threading.Event()

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                parsed = urllib.parse.urlparse(self.path)
                qs = urllib.parse.parse_qs(parsed.query)
                if qs.get("state", [""])[0] == state:
                    auth_result["code"] = qs.get("code", [""])[0]
                    auth_result["error"] = qs.get("error", [""])[0]
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.end_headers()
                self.wfile.write(
                    b"<html><body style='background:#181818;color:#fff;font-family:sans-serif;text-align:center;padding:60px'>"
                    b"<h2 style='color:#76B900'>SMC Linked to Google Drive!</h2>"
                    b"<p>You can close this tab and return to SMC.</p></body></html>"
                )
                done_evt.set()

            def log_message(self, *_args) -> None:
                return

        try:
            with socketserver.TCPServer(("127.0.0.1", 0), Handler) as httpd:
                port = httpd.server_address[1]
                redirect_uri = f"http://127.0.0.1:{port}"
                params = urllib.parse.urlencode(
                    {
                        "client_id": self._client_id,
                        "redirect_uri": redirect_uri,
                        "response_type": "code",
                        "scope": GDRIVE_SCOPE,
                        "access_type": "offline",
                        "prompt": "consent",
                        "state": state,
                    }
                )
                auth_url = f"https://accounts.google.com/o/oauth2/v2/auth?{params}"
                webbrowser.open(auth_url)

                httpd.timeout = 120
                deadline = time.time() + 120
                while not done_evt.is_set() and time.time() < deadline:
                    httpd.handle_request()
        except Exception as exc:
            return False, f"OAuth server error: {exc}"

        if auth_result.get("error"):
            return False, f"Google login cancelled: {auth_result['error']}"
        code = auth_result.get("code")
        if not code:
            return False, "Login timed out."

        try:
            r = requests.post(
                "https://oauth2.googleapis.com/token",
                data={
                    "code": code,
                    "client_id": self._client_id,
                    "client_secret": self._client_secret,
                    "redirect_uri": redirect_uri,
                    "grant_type": "authorization_code",
                },
                timeout=15,
            )
            if not r.ok:
                return False, f"Token exchange failed: {r.text[:200]}"
            tok = r.json()
            self._tokens = {
                "access_token": tok["access_token"],
                "refresh_token": tok.get("refresh_token", self._tokens.get("refresh_token", "")),
                "expires_at": time.time() + int(tok.get("expires_in", 3600)),
            }
            self._save_tokens()
            email = self.get_account_email()
            return True, f"Connected as {email}"
        except Exception as exc:
            return False, str(exc)

    def _get_or_create_folder(self, token: str, name: str, parent_id: str | None = None) -> str | None:
        cache_key = f"{parent_id or 'root'}/{name}"
        if cache_key in self._folder_cache:
            return self._folder_cache[cache_key]

        safe_name = name.replace("'", "\\'")
        q = f"mimeType='application/vnd.google-apps.folder' and name='{safe_name}' and trashed=false"
        if parent_id:
            q += f" and '{parent_id}' in parents"

        r = requests.get(
            "https://www.googleapis.com/drive/v3/files",
            params={"q": q, "fields": "files(id,name)"},
            headers={"Authorization": f"Bearer {token}"},
            timeout=10,
        )
        if r.ok:
            files = r.json().get("files", [])
            if files:
                fid = files[0]["id"]
                self._folder_cache[cache_key] = fid
                return fid

        meta: dict = {"name": name, "mimeType": "application/vnd.google-apps.folder"}
        if parent_id:
            meta["parents"] = [parent_id]
        cr = requests.post(
            "https://www.googleapis.com/drive/v3/files",
            headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
            json=meta,
            timeout=10,
        )
        if cr.ok:
            fid = cr.json()["id"]
            self._folder_cache[cache_key] = fid
            return fid
        return None

    def upload_clip(
        self,
        file_path: Path,
        game_name: str,
        root_folder_name: str = "SMC",
        make_shareable: bool = True,
        on_progress: Callable[[float], None] | None = None,
    ) -> tuple[bool, str]:
        """Upload clip into <root_folder_name>/<GameName>/ on Google Drive and return share link."""
        token = self._ensure_access_token()
        if not token:
            return False, "Google Drive not connected"

        try:
            root_id = self._get_or_create_folder(token, root_folder_name or "SMC")
            game_id = self._get_or_create_folder(token, game_name or "General", parent_id=root_id)
            parent_ids = [game_id] if game_id else ([root_id] if root_id else [])

            meta = {"name": file_path.name}
            if parent_ids:
                meta["parents"] = parent_ids

            total_size = file_path.stat().st_size
            init_resp = requests.post(
                "https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable&fields=id,webViewLink",
                headers={
                    "Authorization": f"Bearer {token}",
                    "Content-Type": "application/json; charset=UTF-8",
                    "X-Upload-Content-Length": str(total_size),
                },
                json=meta,
                timeout=15,
            )
            if not init_resp.ok:
                return False, f"Drive init failed: {init_resp.text[:200]}"

            upload_url = init_resp.headers["Location"]
            chunk_size = 4 * 1024 * 1024
            uploaded = 0
            file_id = ""
            view_link = ""

            with open(file_path, "rb") as f:
                while uploaded < total_size:
                    chunk = f.read(chunk_size)
                    if not chunk:
                        break
                    end = uploaded + len(chunk) - 1
                    r = requests.put(
                        upload_url,
                        headers={
                            "Content-Length": str(len(chunk)),
                            "Content-Range": f"bytes {uploaded}-{end}/{total_size}",
                        },
                        data=chunk,
                        timeout=60,
                    )
                    if r.status_code not in (200, 201, 308):
                        return False, f"Upload chunk failed ({r.status_code})"
                    uploaded += len(chunk)
                    if on_progress and total_size > 0:
                        on_progress(uploaded / total_size)
                    if r.status_code in (200, 201):
                        info = r.json()
                        file_id = info.get("id", "")
                        view_link = info.get("webViewLink", "")

            if make_shareable and file_id:
                requests.post(
                    f"https://www.googleapis.com/drive/v3/files/{file_id}/permissions",
                    headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
                    json={"role": "reader", "type": "anyone"},
                    timeout=10,
                )

            link = view_link or (f"https://drive.google.com/file/d/{file_id}/view" if file_id else "Uploaded!")
            return True, link
        except Exception as exc:
            return False, str(exc)
