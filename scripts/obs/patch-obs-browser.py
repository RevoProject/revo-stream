#!/usr/bin/env python3
"""Adapts obs-browser to an engine without a Qt application.

- Tooltips are dropped: obs-browser shows them through QApplication, which the
  engine does not have, so hovering over a title would crash it.
- Browser sources get the procedure "revo_open_dev_tools", which opens the
  developer tools of Chromium for the page in a window of their own.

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
    patch(root / "obs-browser-source.cpp", SOURCE)
    print("Patched obs-browser")


if __name__ == "__main__":
    main()
