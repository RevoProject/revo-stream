#!/usr/bin/env python3
"""Adapts obs-browser to an engine without a Qt application.

- Tooltips are dropped: obs-browser shows them through QApplication, which the
  engine does not have, so hovering over a title would crash it.
- Browser sources get the procedure "revo_open_dev_tools", which opens the
  developer tools of Chromium for the page in a window of their own.
- "revo_page_state" tells the shape of the pointer over the page, whether
  there is a page to go back or forward to, and whether it is loading, and "revo_navigate" goes there.
- A setting chooses what the page takes the browser for, its user agent.
- Addresses can be blocked, from a list in the settings, from a file, and from
  a list on the web, which is kept and loaded again once a day.
- A new source shows the page of RevoStream.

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

CLIENT += [
    (
        """void BrowserClient::OnLoadEnd(CefRefPtr<CefBrowser>, CefRefPtr<CefFrame> frame, int)
{
""",
        """void BrowserClient::OnLoadEnd(CefRefPtr<CefBrowser> browser, CefRefPtr<CefFrame> frame, int)
{
	if (revo_after_blank && frame->IsMain() && frame->GetURL() != "about:blank") {
		revo_after_blank = false;
		browser->GetHost()->ExecuteDevToolsMethod(0, "Page.resetNavigationHistory", nullptr);
	}

""",
    ),
    (
        """	if (request->GetHeaderByName("origin") == "null") {
""",
        """	/* Asked again when a request is sent on to another address. */
	if (!revo_blocked.empty()) {
		return this;
	}

	if (request->GetHeaderByName("origin") == "null") {
""",
    ),
    (
        """									   CefRefPtr<CefRequest>,
									   CefRefPtr<CefCallback>)
{
	return RV_CONTINUE;
""",
        """									   CefRefPtr<CefRequest> request,
									   CefRefPtr<CefCallback>)
{
	return revo_blocked.blocks(request->GetURL()) ? RV_CANCEL : RV_CONTINUE;
""",
    ),
]

CLIENT_HEADER = [
    (
        "	BrowserSource *bs;\n",
        """	BrowserSource *bs;
	/* Set before the page is made, and read by other threads after. */
	RevoBlockList revo_blocked;
	/* The first page follows an empty one, which must not stay in the history. */
	bool revo_after_blank = false;
""",
    ),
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
        "#include <string>\n",
        "#include <sstream>\n#include <string>\n#include <unordered_set>\n#include <vector>\n",
    ),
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

/* Addresses a page may not load, one in a line: "example.com" is that host,
 * "*.example.com" those below it, and "example.com/ads" a part of it. Lines of
 * a hosts file ("0.0.0.0 example.com") work too, "#" starts a comment. */
class RevoBlockList {
	std::unordered_set<std::string> hosts;
	std::unordered_set<std::string> parents;
	std::vector<std::string> host_globs;
	std::vector<std::string> url_globs;

	static std::string lower(std::string text)
	{
		for (char &c : text) {
			c = c >= 'A' && c <= 'Z' ? (char)(c + 32) : c;
		}
		return text;
	}

	static bool glob(const std::string &pattern, const std::string &text)
	{
		size_t p = 0, t = 0, star = std::string::npos, mark = 0;
		while (t < text.size()) {
			if (p < pattern.size() && pattern[p] == '*') {
				star = p++;
				mark = t;
			} else if (p < pattern.size() && pattern[p] == text[t]) {
				p++;
				t++;
			} else if (star != std::string::npos) {
				p = star + 1;
				t = ++mark;
			} else {
				return false;
			}
		}
		return pattern.find_first_not_of('*', p) == std::string::npos;
	}

	void add(std::string entry)
	{
		const size_t scheme = entry.find("://");
		if (scheme != std::string::npos) {
			entry.erase(0, scheme + 3);
		}
		const size_t slash = entry.find('/');
		const std::string host = lower(entry.substr(0, slash));
		if (host.empty()) {
			return;
		}
		if (slash != std::string::npos && slash + 1 < entry.size()) {
			url_globs.push_back(host + entry.substr(slash) + "*");
		} else if (host.find('*') == std::string::npos) {
			hosts.insert(host);
		} else if (host.rfind("*.", 0) == 0 && host.find('*', 1) == std::string::npos) {
			parents.insert(host.substr(2));
		} else {
			host_globs.push_back(host);
		}
	}

public:
	RevoBlockList() = default;

	explicit RevoBlockList(const std::string &text)
	{
		std::istringstream lines(text);
		for (std::string line; std::getline(lines, line);) {
			std::istringstream words(line);
			std::string word;
			if (!(words >> word) || word[0] == '#') {
				continue;
			}
			if (word != "0.0.0.0" && word != "127.0.0.1" && word != "::" && word != "::1") {
				add(word);
				continue;
			}
			bool alone = true;
			while (words >> word && word[0] != '#') {
				alone = false;
				/* Every hosts file has these names of the computer. */
				if (word != "localhost" && word != "0.0.0.0") {
					add(word);
				}
			}
			if (alone) {
				add(line.substr(line.find_first_not_of(" \\t"), line.find_last_not_of(" \\t\\r") + 1));
			}
		}
	}

	bool empty() const { return hosts.empty() && parents.empty() && host_globs.empty() && url_globs.empty(); }

	bool blocks(const std::string &url) const
	{
		const size_t scheme = url.find("://");
		if (scheme == std::string::npos) {
			return false;
		}
		const std::string rest = url.substr(scheme + 3);
		const size_t end = rest.find_first_of("/?#");
		std::string host = rest.substr(0, end);
		host = lower(host.substr(host.rfind('@') + 1));
		const std::string path = end == std::string::npos ? "" : rest.substr(end);
		const size_t colon = host.find(':', host[0] == '[' ? host.find(']') : 0);
		const std::string name = host.substr(0, colon);

		for (const std::string &text : {name, host}) {
			if (hosts.count(text)) {
				return true;
			}
			for (size_t dot = text.find('.'); dot != std::string::npos; dot = text.find('.', dot + 1)) {
				if (parents.count(text.substr(dot + 1))) {
					return true;
				}
			}
			for (const std::string &pattern : host_globs) {
				if (glob(pattern, text)) {
					return true;
				}
			}
			for (const std::string &pattern : url_globs) {
				if (glob(pattern, text + path)) {
					return true;
				}
			}
		}
		return false;
	}
};
""",
    ),
    (
        "	std::string css;\n",
        """	std::string css;
	std::string revo_user_agent;
	std::string revo_blocked;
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
        '"url", "https://obsproject.com/browser-source"',
        '"url", "https://revostream.in"',
    ),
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

	obs_property_t *blocked =
		obs_properties_add_text(props, "revo_blocked", "Blocked addresses", OBS_TEXT_MULTILINE);
	obs_property_set_long_description(blocked, "One in a line, such as example.com or *.example.com");
	blocked = obs_properties_add_path(props, "revo_blocked_file", "Blocked addresses from a file", OBS_PATH_FILE,
					  "Text files (*.txt *.hosts *.list);;All files (*.*)", nullptr);
	obs_property_set_long_description(blocked, "A text file with such lines, or a hosts file");
	blocked = obs_properties_add_text(props, "revo_blocked_url", "Blocked addresses from a URL", OBS_TEXT_DEFAULT);
	obs_property_set_long_description(blocked, "Address of such a file on the web, loaded again once a day");

	obs_property_t *p = obs_properties_add_text(props, "css",""",
    ),
]

SOURCE = [
    (
        """			new BrowserClient(this, hwaccel && tex_sharing_avail, reroute_audio, webpage_control_level);
""",
        """			new BrowserClient(this, hwaccel && tex_sharing_avail, reroute_audio, webpage_control_level);
		browserClient->revo_blocked = RevoBlockList(revo_blocked);
		browserClient->revo_after_blank = !revo_user_agent.empty();
""",
    ),
    (
        """		auto browser = CefBrowserHost::CreateBrowserSync(windowInfo, browserClient, url, cefBrowserSettings,
								 CefRefPtr<CefDictionaryValue>(), nullptr);
""",
        """		/* The page must not load before its user agent is set, and Chromium
		 * only answers that it is while there is some page. */
		const std::string agent = revo_user_agent;
		const std::string first_url = agent.empty() ? url : std::string("about:blank");
		auto browser = CefBrowserHost::CreateBrowserSync(windowInfo, browserClient, first_url,
								 cefBrowserSettings, CefRefPtr<CefDictionaryValue>(),
								 nullptr);
		if (!!browser && !agent.empty()) {
			CefRefPtr<CefDictionaryValue> params = CefDictionaryValue::Create();
			params->SetString("userAgent", agent);
			CefRefPtr<RevoAgentSetter> setter = new RevoAgentSetter(url);
			setter->registration = browser->GetHost()->AddDevToolsMessageObserver(setter);
			if (!browser->GetHost()->ExecuteDevToolsMethod(0, "Emulation.setUserAgentOverride", params)) {
				setter->Load(browser);
			}
		}
""",
    ),
    (
        "		std::string n_css;\n",
        """		std::string n_css;
		std::string n_agent;
		std::string n_blocked;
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
		n_blocked = obs_data_get_string(settings, "revo_blocked");
		const char *blocked_file = obs_data_get_string(settings, "revo_blocked_file");
		if (*blocked_file) {
			char *lines = os_quick_read_utf8_file(blocked_file);
			if (lines) {
				n_blocked += "\\n";
				n_blocked += lines;
				bfree(lines);
			} else {
				blog(LOG_WARNING, "[obs-browser]: the file of blocked addresses cannot be read");
			}
		}
		const char *blocked_url = obs_data_get_string(settings, "revo_blocked_url");
		if (*blocked_url) {
			n_blocked += "\\n" + RevoWebList(blocked_url, source);
		}
""",
    ),
    (
        "n_restart == restart && n_css == css &&",
        "n_restart == restart && n_css == css && n_agent == revo_user_agent && n_blocked == revo_blocked &&",
    ),
    (
        "		css = n_css;\n",
        """		css = n_css;
		revo_user_agent = n_agent;
		revo_blocked = n_blocked;
""",
    ),
    (
        "static mutex browser_list_mutex;\n",
        """class DevToolsClient : public CefClient {
	IMPLEMENT_REFCOUNTING(DevToolsClient);
};

/* Lists of blocked addresses on the web, by their address. */
struct RevoWebListState {
	bool loading = false;
	time_t tried = 0;
	std::vector<obs_weak_source_t *> waiting;
};
static std::mutex revo_web_lists_mutex;
static std::unordered_map<std::string, RevoWebListState> revo_web_lists;

/* Keeps a list that was loaded, and lets the sources that wait for it go on. */
static void RevoWebListLoaded(const std::string &url, const std::string &path, bool found, const std::string &data)
{
	if (!found) {
		blog(LOG_WARNING, "[obs-browser]: the list of blocked addresses cannot be loaded");
	} else if (!os_quick_write_utf8_file_safe(path.c_str(), data.c_str(), data.size(), false, "tmp", nullptr)) {
		blog(LOG_WARNING, "[obs-browser]: the list of blocked addresses cannot be kept");
	}
	std::vector<obs_weak_source_t *> waiting;
	{
		std::lock_guard<std::mutex> lock(revo_web_lists_mutex);
		RevoWebListState &list = revo_web_lists[url];
		list.loading = false;
		waiting.swap(list.waiting);
	}
	for (obs_weak_source_t *weak : waiting) {
		obs_source_t *source = obs_weak_source_get_source(weak);
		if (source) {
			obs_source_update(source, nullptr);
			obs_source_release(source);
		}
		obs_weak_source_release(weak);
	}
}

class RevoWebListRequest : public CefURLRequestClient {
	static constexpr size_t max_size = 32 * 1024 * 1024;
	const std::string url;
	const std::string path;
	std::string data;

public:
	RevoWebListRequest(const std::string &url_, const std::string &path_) : url(url_), path(path_) {}

	void OnRequestComplete(CefRefPtr<CefURLRequest> request) override
	{
		CefRefPtr<CefResponse> response = request->GetResponse();
		/* A page that starts with "<" is no list but tells of an error. */
		const size_t start = data.find_first_not_of(" \\t\\r\\n");
		const bool found = request->GetRequestStatus() == UR_SUCCESS && !!response &&
				   response->GetStatus() == 200 && data.size() <= max_size &&
				   start != std::string::npos && data[start] != '<';
		RevoWebListLoaded(url, path, found, data);
	}

	void OnDownloadData(CefRefPtr<CefURLRequest>, const void *part, size_t size) override
	{
		if (data.size() <= max_size) {
			data.append((const char *)part, size);
		}
	}

	void OnUploadProgress(CefRefPtr<CefURLRequest>, int64_t, int64_t) override {}
	void OnDownloadProgress(CefRefPtr<CefURLRequest>, int64_t, int64_t) override {}
	bool GetAuthCredentials(bool, const CefString &, int, const CefString &, const CefString &,
				CefRefPtr<CefAuthCallback>) override
	{
		return false;
	}

	IMPLEMENT_REFCOUNTING(RevoWebListRequest);
};

class RevoCancelRequest : public CefTask {
	CefRefPtr<CefURLRequest> request;

public:
	explicit RevoCancelRequest(CefRefPtr<CefURLRequest> request_) : request(request_) {}
	void Execute() override { request->Cancel(); }

	IMPLEMENT_REFCOUNTING(RevoCancelRequest);
};

/* The list as it was loaded last. The first time everything is blocked until it
 * is there, so that the page does not load without it; if it cannot be loaded
 * within 20 seconds, the page is shown all the same. */
static std::string RevoWebList(const std::string &url, obs_source_t *source)
{
	if (url.rfind("https://", 0) != 0 && url.rfind("http://", 0) != 0) {
		blog(LOG_WARNING, "[obs-browser]: the list of blocked addresses needs an address with https://");
		return "";
	}
	char name[48];
	snprintf(name, sizeof(name), "blocked-%016llx.txt", (unsigned long long)std::hash<std::string>()(url));
	char *config_path = obs_module_config_path(name);
	const std::string path = config_path ? config_path : "";
	bfree(config_path);

	const time_t now = time(nullptr);
	struct stat info;
	const bool kept = os_stat(path.c_str(), &info) == 0;
	std::lock_guard<std::mutex> lock(revo_web_lists_mutex);
	RevoWebListState &list = revo_web_lists[url];
	const bool old = !kept || now - info.st_mtime > 24 * 60 * 60;
	if (old && !list.loading && now - list.tried > 60) {
		list.tried = now;
		list.loading = QueueCEFTask([url, path]() {
			CefRefPtr<CefRequest> request = CefRequest::Create();
			request->SetURL(url);
			CefRefPtr<CefURLRequest> started =
				CefURLRequest::Create(request, new RevoWebListRequest(url, path), nullptr);
			if (!started) {
				RevoWebListLoaded(url, path, false, "");
				return;
			}
			CefPostDelayedTask(TID_UI, new RevoCancelRequest(started), 20000);
		});
	}
	if (list.loading) {
		list.waiting.push_back(obs_source_get_weak_source(source));
	}
	if (!kept) {
		return list.loading ? "*" : "";
	}
	char *lines = os_quick_read_utf8_file(path.c_str());
	const std::string text = lines ? lines : "";
	bfree(lines);
	return text;
}

/* Loads the page once Chromium has answered that its user agent is set. */
class RevoAgentSetter : public CefDevToolsMessageObserver {
	const std::string url;

public:
	CefRefPtr<CefRegistration> registration;

	explicit RevoAgentSetter(const std::string &url_) : url(url_) {}

	void Load(CefRefPtr<CefBrowser> browser)
	{
		CefRefPtr<RevoAgentSetter> self(this);
		if (registration) {
			registration = nullptr;
			browser->GetMainFrame()->LoadURL(url);
		}
	}

	void OnDevToolsMethodResult(CefRefPtr<CefBrowser> browser, int, bool, const void *, size_t) override
	{
		Load(browser);
	}

	void OnDevToolsAgentDetached(CefRefPtr<CefBrowser>) override
	{
		CefRefPtr<RevoAgentSetter> self(this);
		registration = nullptr;
	}

	IMPLEMENT_REFCOUNTING(RevoAgentSetter);
};

static mutex browser_list_mutex;
""",
    ),
    ("#include <QApplication>\n", "#include <util/platform.h>\n#include <include/cef_urlrequest.h>\n#include <sys/stat.h>\n#include <unordered_map>\n"),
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
		calldata_set_int(cd, "loading", !!browser && browser->IsLoading());
	};
	proc_handler_add(ph,
			 "void revo_page_state(out int cursor, out int back, out int forward, out int loading)",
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
