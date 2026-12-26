#!/usr/bin/env python3
"""Adapts obs-browser to an engine without a Qt application.

- Tooltips are dropped: obs-browser shows them through QApplication, which the
  engine does not have, so hovering over a title would crash it.
- Browser sources get the procedure "revo_open_dev_tools", which opens the
  developer tools of Chromium for the page in a window of their own.
- "revo_page_state" tells the shape of the pointer over the page and whether
  there is a page to go back or forward to, and "revo_navigate" goes there.
- A setting chooses what the page takes the browser for, its user agent.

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
        "extern bool hwaccel;\n",
        """extern bool hwaccel;

#define REVO_STRING_(value) #value
#define REVO_STRING(value) REVO_STRING_(value)
#define REVO_CHROME " AppleWebKit/537.36 (KHTML, like Gecko) Chrome/" REVO_STRING(CHROME_VERSION_MAJOR) ".0.0.0"

struct RevoUserAgent {
	const char *key;
	const char *label;
	const char *text;
};

inline const RevoUserAgent revo_user_agents[] = {
	{"", "RevoStream (default)", ""},
	{"chrome-windows", "Chrome on Windows",
	 "Mozilla/5.0 (Windows NT 10.0; Win64; x64)" REVO_CHROME " Safari/537.36"},
	{"chrome-mac", "Chrome on macOS",
	 "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)" REVO_CHROME " Safari/537.36"},
	{"chrome-linux", "Chrome on Linux", "Mozilla/5.0 (X11; Linux x86_64)" REVO_CHROME " Safari/537.36"},
	{"firefox", "Firefox on Windows",
	 "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0"},
	{"android", "Android phone", "Mozilla/5.0 (Linux; Android 10; K)" REVO_CHROME " Mobile Safari/537.36"},
	{"iphone", "iPhone",
	 "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) "
	 "Version/18.5 Mobile/15E148 Safari/604.1"},
	{"custom", "Custom", ""},
};
""",
    ),
    (
        "	std::string css;\n",
        """	std::string css;
	std::string revo_user_agent;
""",
    ),
    (
        "	std::atomic<bool> destroying = false;\n",
        """	std::atomic<bool> destroying = false;
	std::atomic<int> revo_cursor = 0;
""",
    ),
]

PLUGIN = [
    (
        """	obs_property_t *p = obs_properties_add_text(props, "css",""",
        """	obs_property_t *agents = obs_properties_add_list(props, "revo_user_agent", "Browser identity (user agent)",
							 OBS_COMBO_TYPE_LIST, OBS_COMBO_FORMAT_STRING);
	for (const RevoUserAgent &agent : revo_user_agents) {
		obs_property_list_add_string(agents, agent.label, agent.key);
	}
	obs_property_set_modified_callback(agents, [](obs_properties_t *props, obs_property_t *, obs_data_t *settings) {
		bool custom = strcmp(obs_data_get_string(settings, "revo_user_agent"), "custom") == 0;
		obs_property_set_visible(obs_properties_get(props, "user_agent"), custom);
		return true;
	});
	obs_properties_add_text(props, "user_agent", "Custom user agent", OBS_TEXT_DEFAULT);

	obs_property_t *p = obs_properties_add_text(props, "css",""",
    ),
]

SOURCE = [
    (
        """		auto browser = CefBrowserHost::CreateBrowserSync(windowInfo, browserClient, url, cefBrowserSettings,
								 CefRefPtr<CefDictionaryValue>(), nullptr);
""",
        """		/* The page must not load before its user agent is set. */
		const std::string agent = revo_user_agent;
		const std::string first_url = agent.empty() ? url : std::string();
		auto browser = CefBrowserHost::CreateBrowserSync(windowInfo, browserClient, first_url,
								 cefBrowserSettings, CefRefPtr<CefDictionaryValue>(),
								 nullptr);
		if (!!browser && !agent.empty()) {
			CefRefPtr<CefDictionaryValue> params = CefDictionaryValue::Create();
			params->SetString("userAgent", agent);
			browser->GetHost()->ExecuteDevToolsMethod(0, "Emulation.setUserAgentOverride", params);
			browser->GetMainFrame()->LoadURL(url);
		}
""",
    ),
    (
        "		std::string n_css;\n",
        """		std::string n_css;
		std::string n_agent;
""",
    ),
    (
        """		n_css = obs_data_get_string(settings, "css");
""",
        """		n_css = obs_data_get_string(settings, "css");
		const std::string agent_key = obs_data_get_string(settings, "revo_user_agent");
		if (agent_key == "custom") {
			n_agent = obs_data_get_string(settings, "user_agent");
		} else {
			for (const RevoUserAgent &agent : revo_user_agents) {
				if (agent_key == agent.key) {
					n_agent = agent.text;
				}
			}
		}
""",
    ),
    (
        "n_restart == restart && n_css == css &&",
        "n_restart == restart && n_css == css && n_agent == revo_user_agent &&",
    ),
    (
        "		css = n_css;\n",
        """		css = n_css;
		revo_user_agent = n_agent;
""",
    ),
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
    patch(root / "obs-browser-plugin.cpp", PLUGIN)
    patch(root / "obs-browser-source.cpp", SOURCE)
    print("Patched obs-browser")


if __name__ == "__main__":
    main()
