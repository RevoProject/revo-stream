#!/usr/bin/env python3
"""Adapts obs-browser to an engine without a Qt application.

- Tooltips are dropped: obs-browser shows them through QApplication, which the
  engine does not have, so hovering over a title would crash it.
- Browser sources get the procedure "revo_open_dev_tools", which opens the
  developer tools of Chromium for the page in a window of their own.
- "revo_page_state" tells the shape of the pointer over the page and whether
  there is a page to go back or forward to, and "revo_navigate" goes there.

Usage: patch-obs-browser.py OBS_BROWSER_SOURCE
Running it twice changes nothing; a source it does not know is an error.
"""

import sys
from pathlib import Path

MARK = "revo_open_dev_tools"

CLIENT = [
    ("#include <QApplication>\n#include <QThread>\n#include <QToolTip>\n", ""),
    (
        """bool BrowserClient::OnTooltip(CefRefPtr<CefBrowser>, CefString &text)
{
	std::string str_text = text;
	QMetaObject::invokeMethod(QCoreApplication::instance()->thread(),
				  [str_text]() { QToolTip::showText(QCursor::pos(), str_text.c_str()); });
	return true;
""",
        """bool BrowserClient::OnTooltip(CefRefPtr<CefBrowser>, CefString &)
{
	return true;
""",
    ),
    (
        "bool BrowserClient::OnTooltip(",
        """bool BrowserClient::OnCursorChange(CefRefPtr<CefBrowser>, CefCursorHandle, cef_cursor_type_t type,
				   const CefCursorInfo &)
{
	if (valid()) {
		bs->revo_cursor = (int)type;
	}
	return true;
}

bool BrowserClient::OnTooltip(""",
    ),
]

CLIENT_HEADER = [
    (
        "	virtual bool OnTooltip(CefRefPtr<CefBrowser> browser, CefString &text) override;\n",
        """	virtual bool OnTooltip(CefRefPtr<CefBrowser> browser, CefString &text) override;
	virtual bool OnCursorChange(CefRefPtr<CefBrowser> browser, CefCursorHandle cursor, cef_cursor_type_t type,
				    const CefCursorInfo &custom_cursor_info) override;
""",
    ),
]

SOURCE_HEADER = [
    (
        "	std::atomic<bool> destroying = false;\n",
        """	std::atomic<bool> destroying = false;
	std::atomic<int> revo_cursor = 0;
""",
    ),
]

SOURCE = [
    (
        "static mutex browser_list_mutex;\n",
        """class DevToolsClient : public CefClient {
	IMPLEMENT_REFCOUNTING(DevToolsClient);
};

static mutex browser_list_mutex;
""",
    ),
    ("#include <QApplication>\n", ""),
    (
        "#ifdef ENABLE_BROWSER_QT_LOOP\n#include <QEventLoop>\n",
        "#ifdef ENABLE_BROWSER_QT_LOOP\n#include <QApplication>\n#include <QEventLoop>\n",
    ),
    (
        "	/* defer update */\n	obs_source_update(source, nullptr);\n",
        """	auto devToolsFunction = [](void *p, calldata_t *) {
		((BrowserSource *)p)
			->ExecuteOnBrowser(
				[](CefRefPtr<CefBrowser> cefBrowser) {
					CefWindowInfo windowInfo;
#ifdef _WIN32
					windowInfo.SetAsPopup(nullptr, "DevTools");
#endif
					/* Without a client of its own the window would use
					 * the one of the source, which draws off screen. */
					cefBrowser->GetHost()->ShowDevTools(windowInfo, new DevToolsClient(),
									    CefBrowserSettings(), CefPoint());
				},
				true);
	};
	proc_handler_add(ph, "void revo_open_dev_tools()", devToolsFunction, (void *)this);

	auto pageStateFunction = [](void *p, calldata_t *cd) {
		BrowserSource *bs = (BrowserSource *)p;
		CefRefPtr<CefBrowser> browser = bs->GetBrowser();
		calldata_set_int(cd, "cursor", bs->revo_cursor);
		calldata_set_int(cd, "back", !!browser && browser->CanGoBack());
		calldata_set_int(cd, "forward", !!browser && browser->CanGoForward());
	};
	proc_handler_add(ph, "void revo_page_state(out int cursor, out int back, out int forward)",
			 pageStateFunction, (void *)this);

	auto navigateFunction = [](void *p, calldata_t *cd) {
		bool forward = calldata_int(cd, "forward") != 0;
		((BrowserSource *)p)
			->ExecuteOnBrowser(
				[forward](CefRefPtr<CefBrowser> cefBrowser) {
					if (forward) {
						cefBrowser->GoForward();
					} else {
						cefBrowser->GoBack();
					}
				},
				true);
	};
	proc_handler_add(ph, "void revo_navigate(in int forward)", navigateFunction, (void *)this);

	/* defer update */
	obs_source_update(source, nullptr);
""",
    ),
]


def patch(path, changes):
    text = path.read_text(encoding="utf-8")
    for old, new in changes:
        if text.count(old) != 1:
            raise SystemExit(f"{path}: expected exactly once:\n{old}")
        text = text.replace(old, new)
    path.write_text(text, encoding="utf-8", newline="\n")


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    root = Path(sys.argv[1])
    if MARK in (root / "obs-browser-source.cpp").read_text(encoding="utf-8"):
        print("obs-browser is already patched")
        return
    patch(root / "browser-client.cpp", CLIENT)
    patch(root / "browser-client.hpp", CLIENT_HEADER)
    patch(root / "obs-browser-source.hpp", SOURCE_HEADER)
    patch(root / "obs-browser-source.cpp", SOURCE)
    print("Patched obs-browser")


if __name__ == "__main__":
    main()
