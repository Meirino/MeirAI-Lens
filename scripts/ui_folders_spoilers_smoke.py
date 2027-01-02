r"""UI smoke for M5-05 hidden-subfolder management and M5-06 spoiler blur.

Prepare a temporary copy of safe synthetic demo images arranged as:
  root.png, keep/a.png, hide/b.png, hide/deep/c.png, hide2/d.png
seed-app it into a fresh data dir, launch the release app with
MEIRAI_LENS_NO_AUTOSCAN=1 and CDP port 9222, then run this script.

Assumes a fresh typed-settings/localStorage profile (or reset via CDP first).
"""

from __future__ import annotations

import json
import sys
import time
from pathlib import Path

try:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
except Exception:
    pass

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
from cdp import CDP  # noqa: E402

passed: list[str] = []


def check(condition, message):
    if not condition:
        raise AssertionError(message)
    passed.append(message)
    print(f"PASS  {message}")


def press_window(c: CDP, key: str):
    c.eval(
        """(() => {
            const opts = {key: %s, code: %s, bubbles: true, cancelable: true};
            window.dispatchEvent(new KeyboardEvent('keydown', opts));
            window.dispatchEvent(new KeyboardEvent('keyup', opts));
        })()"""
        % (json.dumps(key), json.dumps(key))
    )


def open_settings_folders(c: CDP):
    c.eval(
        "[...document.querySelectorAll('.settings-tab')].find(b => b.textContent.trim() === 'Folders').click(); true"
    )
    c.wait_for("document.querySelector('.folder-tree-root-row')", 8)


def expand_root(c: CDP):
    c.eval("document.querySelector('.folder-tree-root-row .folder-expand').click(); true")
    c.wait_for("document.querySelectorAll('.folder-node').length >= 3", 5)


def folder_row(rel_path: str) -> str:
    return (
        "[...document.querySelectorAll('.folder-node')].find(n => n.getAttribute('title') === %s)"
        % json.dumps(rel_path)
    )


def click_folder_eye(c: CDP, rel_path: str):
    c.eval(f"({folder_row(rel_path)}).querySelector('.folder-eye').click(); true")


def wait_folder_eye_label(c: CDP, rel_path: str, label: str, timeout: float = 8):
    c.wait_for(
        f"({folder_row(rel_path)}) && ({folder_row(rel_path)}).querySelector('.folder-eye')?.getAttribute('aria-label') === {json.dumps(label)}",
        timeout,
    )


def wait_summary(c: CDP, subfolders: int, images: int, timeout: float = 8):
    text = f"{subfolders} subfolder{'s' if subfolders != 1 else ''} hidden · {images} images hidden"
    c.wait_for(
        "document.querySelector('.folder-tree-summary')?.textContent.includes(%s)"
        % json.dumps(text),
        timeout,
    )


def backend_spoiled(c: CDP, card_id: int) -> bool:
    result = c.eval(
        """(async () => {
            const r = await window.__TAURI_INTERNALS__.invoke('search_images', {
                request: {query: '', sort: 'newest', cursor: null, limit: 120}
            });
            const item = r.items.find(i => i.id === %d);
            return item ? item.spoiled : null;
        })()"""
        % card_id
    )
    return bool(result)


def main():
    c = CDP()
    c.send("Runtime.enable")
    c.send("Page.enable")
    c.wait_for("document.querySelectorAll('.card').length === 5", 15)
    c.wait_for("document.querySelector('.side-settings-btn')", 5)

    # --- M5-05: Settings -> Folders tree, hide/unhide, nested rules, Show all.
    c.click(".side-settings-btn")
    c.wait_for("document.querySelector('.settings-dialog')", 5)
    open_settings_folders(c)
    wait_summary(c, 0, 0)
    expand_root(c)
    titles = c.eval(
        "[...document.querySelectorAll('.folder-node')].map(n => n.getAttribute('title')).sort()"
    )
    check(
        titles == ["hide", "hide2", "keep"],
        f"folder tree shows top-level subfolders hide/hide2/keep (got {titles})",
    )
    c.eval(f"({folder_row('hide')}).querySelector('.folder-expand').click(); true")
    c.wait_for(f"!!({folder_row('hide/deep')})", 5)
    check(True, "subfolder tree expands nested hide/deep node")

    click_folder_eye(c, "hide")
    wait_summary(c, 1, 2)
    wait_folder_eye_label(c, "hide", "Show folder hide")
    check(
        c.eval(f"({folder_row('hide')}).classList.contains('is-hidden')")
        and c.eval(f"({folder_row('hide/deep')}).classList.contains('is-inherited')")
        and c.eval(f"({folder_row('hide/deep')}).querySelector('.folder-eye').disabled"),
        "hiding hide marks the subtree inherited-hidden and disables the child toggle",
    )
    press_window(c, "Escape")
    c.wait_for("!document.querySelector('.settings-dialog')", 5)
    c.wait_for(
        "(document.querySelector('.gallery-info')?.textContent || '').includes('3 images') && document.querySelectorAll('.card').length === 3",
        10,
    )
    check(True, "hiding a folder updates the gallery live to 3 visible images")

    c.set_input(".search-input", "folder:hide")
    c.wait_for("document.querySelectorAll('.card').length === 1", 8)
    check(
        c.eval(
            "window.__TAURI_INTERNALS__.invoke('search_images', {request: {query: 'folder:hide', sort: 'newest', cursor: null, limit: 120}}).then(r => r.total === 1 && r.items.length === 1 && r.items[0].folder === 'hide2')"
        ),
        "search excludes hidden hide/hide-deep images while keeping visible hide2",
    )
    c.set_input(".search-input", "")
    c.wait_for("document.querySelectorAll('.card').length === 3", 8)

    c.eval("window.dispatchEvent(new KeyboardEvent('keydown', {key: ',', code: 'Comma', ctrlKey: true, bubbles: true, cancelable: true})); true")
    c.wait_for("document.querySelector('.settings-dialog')", 5)
    open_settings_folders(c)
    expand_root(c)
    click_folder_eye(c, "hide")
    wait_summary(c, 0, 0)
    press_window(c, "Escape")
    c.wait_for("!document.querySelector('.settings-dialog') && document.querySelectorAll('.card').length === 5", 10)
    check(True, "unhiding hide restores all 5 cards without a rescan")

    # Nested rule: hide child explicitly, hide parent, unhide parent -> child stays hidden.
    c.click(".side-settings-btn")
    c.wait_for("document.querySelector('.settings-dialog')", 5)
    open_settings_folders(c)
    expand_root(c)
    c.eval(f"({folder_row('hide')}).querySelector('.folder-expand').click(); true")
    c.wait_for(f"!!({folder_row('hide/deep')})", 5)
    click_folder_eye(c, "hide/deep")
    wait_summary(c, 1, 1)
    wait_folder_eye_label(c, "hide/deep", "Show folder hide/deep")
    click_folder_eye(c, "hide")
    wait_summary(c, 2, 2)
    click_folder_eye(c, "hide")
    wait_summary(c, 1, 1)
    wait_folder_eye_label(c, "hide", "Hide folder hide")
    wait_folder_eye_label(c, "hide/deep", "Show folder hide/deep")
    check(
        c.eval(f"({folder_row('hide/deep')}).classList.contains('is-hidden')")
        and not c.eval(f"({folder_row('hide/deep')}).classList.contains('is-inherited')"),
        "nested explicit child rule stays hidden after parent unhide",
    )
    click_folder_eye(c, "hide/deep")
    wait_summary(c, 0, 0)

    # Show all reset action.
    click_folder_eye(c, "hide")
    wait_summary(c, 1, 2)
    click_folder_eye(c, "keep")
    wait_summary(c, 2, 3)
    c.eval("[...document.querySelectorAll('.folder-tree-toolbar button')].find(b => b.textContent.trim() === 'Show all').click(); true")
    wait_summary(c, 0, 0)
    press_window(c, "Escape")
    c.wait_for("!document.querySelector('.settings-dialog') && document.querySelectorAll('.card').length === 5", 10)
    check(True, "Show all clears hidden rules and restores all 5 cards")

    # --- M5-06: spoiler toggle, quick-look/detail blur, temporary reveal, persistence.
    first_id = int(c.eval("Number(document.querySelector('.card').dataset.cardId)"))
    c.eval("document.querySelector('.card .card-actions button[aria-label=\"Spoil image\"]').click(); true")
    c.wait_for(
        "document.querySelector('.card .card-image').classList.contains('is-spoiled') && document.querySelector('.card-spoiler-title')?.textContent === 'Spoiler'",
        6,
    )
    c.wait_for(
        "window.__TAURI_INTERNALS__.invoke('search_images', {request: {query: '', sort: 'newest', cursor: null, limit: 120}}).then(r => r.items.find(i => i.id === %d)?.spoiled === true)"
        % first_id,
        6,
    )
    check(True, "card Spoiler button blurs the thumbnail and persists spoiled=true to the catalog")

    c.eval("document.querySelector('.card .card-actions button[aria-label=\"Quick look\"]').click(); true")
    c.wait_for("document.querySelector('.quicklook-overlay')", 6)
    c.wait_for("document.querySelector('.quick-image-btn.is-spoiled') && document.querySelector('.spoiler-reveal-overlay')", 8)
    check(True, "quick look starts blurred for a spoiled image")
    c.eval("document.querySelector('.quick-image-btn').click(); true")
    c.wait_for("!document.querySelector('.quick-image-btn').classList.contains('is-spoiled')", 6)
    check(backend_spoiled(c, first_id), "quick-look reveal is temporary; catalog spoiler flag stays true")
    press_window(c, "Escape")
    c.wait_for("!document.querySelector('.quicklook-overlay')", 5)
    check(
        not c.eval("document.querySelector('.card .card-image').classList.contains('is-spoiled')"),
        "session reveal unblurs the spoiled card without clearing its persisted flag",
    )
    c.eval("document.querySelector('.card .card-actions button[aria-label=\"Remove spoiler\"]').click(); true")
    c.wait_for("!document.querySelector('.card .card-image').classList.contains('is-spoiled')", 6)
    c.wait_for(
        "window.__TAURI_INTERNALS__.invoke('search_images', {request: {query: '', sort: 'newest', cursor: null, limit: 120}}).then(r => r.items.find(i => i.id === %d)?.spoiled === false)"
        % first_id,
        6,
    )
    check(True, "Remove spoiler clears the card blur and persisted flag")

    second_id = int(c.eval("Number(document.querySelectorAll('.card')[1].dataset.cardId)"))
    c.eval("document.querySelectorAll('.card')[1].querySelector('.card-actions button[aria-label=\"Spoil image\"]').click(); true")
    c.wait_for(
        "document.querySelectorAll('.card')[1].querySelector('.card-image').classList.contains('is-spoiled')",
        6,
    )
    c.eval(
        """(() => {
            const card = document.querySelectorAll('.card')[1];
            card.focus();
            card.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', code: 'Enter', bubbles: true, cancelable: true}));
            return true;
        })()"""
    )
    c.wait_for("document.querySelector('.detail-overlay')", 8)
    c.wait_for("document.querySelector('.detail-preview.is-spoiled') && document.querySelector('.spoiler-reveal-btn')", 10)
    check(True, "detail overlay starts blurred for a spoiled image")
    c.eval("document.querySelector('.spoiler-reveal-btn').click(); true")
    c.wait_for("document.querySelector('.detail-preview') && !document.querySelector('.detail-preview').classList.contains('is-spoiled')", 6)
    check(backend_spoiled(c, second_id), "detail reveal is temporary; catalog spoiler flag stays true")
    press_window(c, "Escape")
    c.wait_for("!document.querySelector('.detail-overlay')", 5)
    c.eval("document.querySelectorAll('.card')[1].querySelector('.card-actions button[aria-label=\"Remove spoiler\"]').click(); true")
    c.wait_for(
        "window.__TAURI_INTERNALS__.invoke('search_images', {request: {query: '', sort: 'newest', cursor: null, limit: 120}}).then(r => r.items.find(i => i.id === %d)?.spoiled === false)"
        % second_id,
        6,
    )

    print(f"\nFolder/spoiler UI smoke passed: {len(passed)} checks")


if __name__ == "__main__":
    main()
