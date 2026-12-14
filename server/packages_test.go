package main

import (
	"context"
	"encoding/json"
	"net/http"
	"strings"
	"testing"
)

func TestParsePackageLine(t *testing.T) {
	cases := []struct {
		line    string
		name    string
		path    string
		version int64
		uid     int
		ok      bool
	}{
		{
			"package:/data/app/~~_Yi4RMW_1TFUhCEJz9Z__A==/com.nearme.gamecenter-fMkV_g_hb2zBH0NBoYWiHA==/base.apk=com.nearme.gamecenter versionCode:123 uid:10123",
			"com.nearme.gamecenter",
			"/data/app/~~_Yi4RMW_1TFUhCEJz9Z__A==/com.nearme.gamecenter-fMkV_g_hb2zBH0NBoYWiHA==/base.apk",
			123,
			10123,
			true,
		},
		{
			"package:/system_ext/priv-app/Settings/Settings.apk=com.android.settings versionCode:34 uid:1000",
			"com.android.settings",
			"/system_ext/priv-app/Settings/Settings.apk",
			34,
			1000,
			true,
		},
		{
			"package:com.android.shell versionCode:1 uid:2000",
			"com.android.shell",
			"",
			1,
			2000,
			true,
		},
		{
			"package:com.android.shell",
			"com.android.shell",
			"",
			-1,
			-1,
			true,
		},
		{
			"  package:com.example.app versionCode:7 uid:1010002\r",
			"com.example.app",
			"",
			7,
			1010002,
			true,
		},
		{"Users:", "", "", 0, 0, false},
		{"package:", "", "", 0, 0, false},
	}
	for _, c := range cases {
		name, path, version, uid, ok := parsePackageLine(c.line)
		if ok != c.ok || name != c.name || path != c.path || version != c.version || uid != c.uid {
			t.Errorf("%q: got (%q, %q, %d, %d, %v), want (%q, %q, %d, %d, %v)",
				c.line, name, path, version, uid, ok, c.name, c.path, c.version, c.uid, c.ok)
		}
	}
}

func TestParseUserIDs(t *testing.T) {
	out := `Users:
	UserInfo{0:Owner:c13} running
	UserInfo{10:Work profile:30} running
	UserInfo{10:Work profile:30} running
`
	ids := parseUserIDs(out)
	if len(ids) != 2 || ids[0] != 0 || ids[1] != 10 {
		t.Fatalf("got %v, want [0 10]", ids)
	}
	if got := parseUserIDs("no users here"); len(got) != 0 {
		t.Fatalf("got %v, want none", got)
	}
}

func TestNormalizeLocale(t *testing.T) {
	cases := map[string]string{
		"id-ID":       "id-ID",
		"id_ID":       "id-ID",
		" en ":        "en",
		"en-us":       "en-US",
		"en-US-x-foo": "en-US",
		"e":           "",
		"12-ID":       "",
		"":            "",
	}
	for in, want := range cases {
		if got := normalizeLocale(in); got != want {
			t.Errorf("normalizeLocale(%q) = %q, want %q", in, got, want)
		}
	}

	config := localeConfig("id_ID")
	if config.Language != [2]uint8{'i', 'd'} || config.Country != [2]uint8{'I', 'D'} {
		t.Fatalf("localeConfig(id_ID) = %#v", config)
	}
	if fallback := localeConfig(""); fallback.Language != [2]uint8{'e', 'n'} {
		t.Fatalf("localeConfig(\"\") = %#v", fallback)
	}
}

func TestBuildPackageInfosUsesLocale(t *testing.T) {
	resetAPKCache()
	old := apkMetaReader
	var gotLocale string
	apkMetaReader = func(path, locale string) apkMeta {
		gotLocale = locale
		return apkMeta{Label: "Localized", VersionName: "1", VersionCode: 1}
	}
	t.Cleanup(func() {
		apkMetaReader = old
		resetAPKCache()
	})

	snap := testSnapshot()
	snap.Locale = "id-ID"
	got := buildPackageInfos(snap, []string{"com.example.user"})
	if gotLocale != "id-ID" {
		t.Fatalf("locale = %q, want id-ID", gotLocale)
	}
	if info := got[0].(packageInfo); info.AppLabel != "Localized" {
		t.Fatalf("label = %q", info.AppLabel)
	}
}

func testSnapshot() *packageSnapshot {
	return &packageSnapshot{
		Entries: map[string][]packageEntry{
			"com.android.settings": {
				{Name: "com.android.settings", Path: "/system/Settings.apk", VersionCode: 34, UID: 1000, UserID: 0, System: true},
			},
			"com.example.multi": {
				{Name: "com.example.multi", Path: "/data/app/multi/base.apk", VersionCode: 42, UID: 10050, UserID: 0},
				{Name: "com.example.multi", Path: "/data/app/multi/base.apk", VersionCode: 42, UID: 1010050, UserID: 10},
			},
			"com.example.user": {
				{Name: "com.example.user", Path: "/data/app/user/base.apk", VersionCode: 7, UID: 10060, UserID: 0},
			},
		},
		Names:  []string{"com.android.settings", "com.example.multi", "com.example.user"},
		Locale: "en",
	}
}

func fakeAPKMeta(t *testing.T) {
	t.Helper()
	resetAPKCache()
	old := apkMetaReader
	apkMetaReader = func(path, locale string) apkMeta {
		switch path {
		case "/system/Settings.apk":
			return apkMeta{Label: "Settings", VersionName: "14.0", VersionCode: 34}
		case "/data/app/multi/base.apk":
			return apkMeta{Label: "Multi", VersionName: "1.2.3", VersionCode: 42}
		default:
			return apkMeta{}
		}
	}
	t.Cleanup(func() {
		apkMetaReader = old
		resetAPKCache()
	})
}

func resetAPKCache() {
	apkCache.Lock()
	apkCache.values = nil
	apkCache.Unlock()
}

func TestFilterPackageNames(t *testing.T) {
	snap := testSnapshot()
	tests := []struct {
		typ  string
		want string
	}{
		{"system", "com.android.settings"},
		{"user", "com.example.multi,com.example.user"},
		{"all", "com.android.settings,com.example.multi,com.example.user"},
		{"", "com.android.settings,com.example.multi,com.example.user"},
		{"unknown", "com.android.settings,com.example.multi,com.example.user"},
	}
	for _, tt := range tests {
		if got := strings.Join(filterPackageNames(snap, tt.typ), ","); got != tt.want {
			t.Errorf("type %q: got %q, want %q", tt.typ, got, tt.want)
		}
	}
}

func TestBuildPackageInfosMultiUserAndOrder(t *testing.T) {
	fakeAPKMeta(t)
	snap := testSnapshot()
	got := buildPackageInfos(snap, []string{"com.example.multi", "missing.pkg", "com.example.multi"})
	if len(got) != 5 {
		t.Fatalf("got %d entries, want 5: %#v", len(got), got)
	}

	first, ok := got[0].(packageInfo)
	if !ok || first.PackageName != "com.example.multi" || first.AppLabel != "Multi" || first.VersionName != "1.2.3" {
		t.Fatalf("first entry: %#v", got[0])
	}
	if first.UID == nil || *first.UID != 10050 || first.UserID == nil || *first.UserID != 0 {
		t.Fatalf("first uid/user: %#v", first)
	}
	second := got[1].(packageInfo)
	if second.UID == nil || *second.UID != 1010050 || second.UserID == nil || *second.UserID != 10 {
		t.Fatalf("second uid/user: %#v", second)
	}
	if errEntry, ok := got[2].(packageInfoError); !ok || errEntry.PackageName != "missing.pkg" || errEntry.Error == "" {
		t.Fatalf("missing entry: %#v", got[2])
	}
	if again := got[3].(packageInfo); again.UID == nil || *again.UID != 10050 {
		t.Fatalf("duplicate package entry: %#v", got[3])
	}
}

func TestBuildPackageInfosFallsBackToPackageName(t *testing.T) {
	fakeAPKMeta(t)
	snap := &packageSnapshot{
		Entries: map[string][]packageEntry{
			"com.example.noapk": {
				{Name: "com.example.noapk", VersionCode: -1, UID: 10070, UserID: 0},
			},
		},
	}
	got := buildPackageInfos(snap, []string{"com.example.noapk"})
	info := got[0].(packageInfo)
	if info.AppLabel != "com.example.noapk" || info.VersionCode != 0 {
		t.Fatalf("fallback: %#v", info)
	}
}

func withPackages(t *testing.T, snap *packageSnapshot) {
	t.Helper()
	old := packageLoader
	packageLoader = func(context.Context) (*packageSnapshot, error) { return snap, nil }
	t.Cleanup(func() { packageLoader = old })
}

func TestPackageEndpoints(t *testing.T) {
	setup()
	fakeAPKMeta(t)
	withPackages(t, testSnapshot())

	w := do("POST", "/packages/list", `{"type":"system"}`, okHdr)
	if w.Code != http.StatusOK {
		t.Fatalf("list status %d: %s", w.Code, w.Body.String())
	}
	var names []string
	if err := json.Unmarshal(w.Body.Bytes(), &names); err != nil || len(names) != 1 || names[0] != "com.android.settings" {
		t.Fatalf("list: %v %s", err, w.Body.String())
	}

	w = do("POST", "/packages/info", `{"packages":["com.example.multi","missing.pkg"]}`, okHdr)
	if w.Code != http.StatusOK {
		t.Fatalf("info status %d: %s", w.Code, w.Body.String())
	}
	var infos []map[string]any
	if err := json.Unmarshal(w.Body.Bytes(), &infos); err != nil {
		t.Fatal(err)
	}
	if len(infos) != 3 || infos[0]["userId"] != float64(0) || infos[1]["userId"] != float64(10) || infos[2]["error"] == nil {
		t.Fatalf("info: %#v", infos)
	}

	// A single string is accepted too, like the legacy helper.
	w = do("POST", "/packages/info", `{"packages":"com.example.user"}`, okHdr)
	if w.Code != http.StatusOK || !strings.Contains(w.Body.String(), `"packageName":"com.example.user"`) {
		t.Fatalf("single package: %d %s", w.Code, w.Body.String())
	}

	if w := do("POST", "/packages/info", `{"packages":[]}`, okHdr); w.Code != http.StatusOK || strings.TrimSpace(w.Body.String()) != "[]" {
		t.Fatalf("empty info: %d %s", w.Code, w.Body.String())
	}
	tooMany := `{"packages":[` + strings.TrimSuffix(strings.Repeat(`"x",`, maxPackageList+1), ",") + `]}`
	if w := do("POST", "/packages/info", tooMany, okHdr); w.Code != http.StatusBadRequest {
		t.Fatalf("too many: %d %s", w.Code, w.Body.String())
	}
}

func TestPackageEndpointSecurity(t *testing.T) {
	setup()
	withPackages(t, testSnapshot())
	cases := []struct {
		name   string
		method string
		path   string
		body   string
		hdr    map[string]string
		want   int
	}{
		{"no token", "POST", "/packages/list", `{}`, map[string]string{"Content-Type": "application/json"}, http.StatusUnauthorized},
		{"text/plain", "POST", "/packages/info", `{"packages":[]}`, map[string]string{"Content-Type": "text/plain", "Authorization": okHdr["Authorization"]}, http.StatusUnsupportedMediaType},
		{"foreign origin", "POST", "/packages/list", `{}`, map[string]string{"Content-Type": "application/json", "Authorization": okHdr["Authorization"], "Origin": "https://evil.com"}, http.StatusForbidden},
		{"GET", "GET", "/packages/list", "", okHdr, http.StatusMethodNotAllowed},
		{"bad json", "POST", "/packages/info", `{"packages":3}`, okHdr, http.StatusBadRequest},
	}
	for _, c := range cases {
		if got := do(c.method, c.path, c.body, c.hdr).Code; got != c.want {
			t.Errorf("%s: got %d, want %d", c.name, got, c.want)
		}
	}
}

func TestPackageEndpointLoaderError(t *testing.T) {
	setup()
	old := packageLoader
	packageLoader = func(context.Context) (*packageSnapshot, error) {
		return nil, context.DeadlineExceeded
	}
	t.Cleanup(func() { packageLoader = old })

	if w := do("POST", "/packages/list", `{}`, okHdr); w.Code != http.StatusBadGateway {
		t.Fatalf("got %d, want 502: %s", w.Code, w.Body.String())
	}
}
