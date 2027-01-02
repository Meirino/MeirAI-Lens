"""Tiny Chrome DevTools Protocol helper for UI smoke checks of the Tauri WebView.

Launch the debug build with:
  WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222
  MEIRAI_LENS_DATA_DIR=<seeded data dir> MEIRAI_LENS_NO_AUTOSCAN=1

Then use:
  python scripts/cdp.py eval "document.title"
  python scripts/cdp.py shot docs/assets/ui-gallery.png
"""

from __future__ import annotations

import base64
import json
import sys
import time
import urllib.request

import websocket


class CDP:
    def __init__(self, port: int = 9222, connect_timeout: float = 30.0):
        deadline = time.time() + connect_timeout
        last_error = None
        while True:
            try:
                pages = json.load(
                    urllib.request.urlopen(f"http://127.0.0.1:{port}/json", timeout=3)
                )
                page = next((p for p in pages if p.get("type") == "page"), None)
                if page is None:
                    raise RuntimeError(f"No page target on CDP port {port}")
                self.ws = websocket.create_connection(
                    page["webSocketDebuggerUrl"], timeout=30, suppress_origin=True
                )
                self._id = 0
                return
            except Exception as exc:  # WebView2/devtools can take several seconds on CI
                last_error = exc
                if time.time() >= deadline:
                    raise last_error
                time.sleep(0.25)

    def send(self, method: str, params=None):
        self._id += 1
        msg_id = self._id
        self.ws.send(json.dumps({"id": msg_id, "method": method, "params": params or {}}))
        while True:
            resp = json.loads(self.ws.recv())
            if resp.get("id") == msg_id:
                if "error" in resp:
                    raise RuntimeError(resp["error"])
                return resp.get("result", {})

    def eval(self, expr: str):
        res = self.send(
            "Runtime.evaluate",
            {"expression": expr, "returnByValue": True, "awaitPromise": True},
        )
        result = res.get("result", {})
        if res.get("exceptionDetails"):
            raise RuntimeError(res["exceptionDetails"])
        return result.get("value")

    def screenshot(self, path: str):
        data = self.send("Page.captureScreenshot", {"format": "png", "captureBeyondViewport": False})
        with open(path, "wb") as f:
            f.write(base64.b64decode(data["data"]))

    def wait_for(self, expr: str, timeout: float = 10.0, interval: float = 0.15):
        deadline = time.time() + timeout
        while time.time() < deadline:
            try:
                # Coerce to a boolean in the page: DOM nodes and other objects
                # cannot be returned by value over CDP.
                if self.eval(f"Boolean({expr})"):
                    return True
            except Exception:
                pass
            time.sleep(interval)
        raise TimeoutError(f"Timed out waiting for: {expr}")

    def set_input(self, selector: str, text: str):
        self.eval(
            """(() => {
                const el = document.querySelector(%s);
                const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
                setter.call(el, %s);
                el.dispatchEvent(new Event('input', { bubbles: true }));
                return el.value;
            })()"""
            % (json.dumps(selector), json.dumps(text))
        )

    def click(self, selector: str):
        self.eval(
            """(() => {
                const el = document.querySelector(%s);
                if (!el) throw new Error('Missing selector: ' + %s);
                el.click();
                return true;
            })()"""
            % (json.dumps(selector), json.dumps(selector))
        )

    def key(self, key: str, code: str | None = None, target: str = "window"):
        """Dispatch a keydown (and keyup) in JS. Works for React/global listeners."""
        code = code or key
        self.eval(
            """(() => {
                const t = %s === 'window' ? window : document.querySelector(%s);
                if (!t) throw new Error('Missing key target');
                const opts = {key: %s, code: %s, bubbles: true, cancelable: true};
                t.dispatchEvent(new KeyboardEvent('keydown', opts));
                t.dispatchEvent(new KeyboardEvent('keyup', opts));
                return true;
            })()"""
            % (json.dumps(target), json.dumps(target), json.dumps(key), json.dumps(code))
        )


if __name__ == "__main__":
    c = CDP()
    cmd = sys.argv[1] if len(sys.argv) > 1 else "eval"
    if cmd == "eval":
        value = c.eval(sys.argv[2])
        print(value if isinstance(value, str) else json.dumps(value, indent=2))
    elif cmd == "shot":
        c.screenshot(sys.argv[2])
        print("saved", sys.argv[2])
    else:
        raise SystemExit(f"unknown command {cmd}")
