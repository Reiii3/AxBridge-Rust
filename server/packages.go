// Package discovery for the /packages endpoints.
//
// Android has no stable command that returns the user-visible app label, so the
// package list comes from `pm` and the label/version name are read straight from
// each requested APK. That works without the AxManager WebView and without a
// running Android runtime inside the server.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/shogo82148/androidbinary"
	"github.com/shogo82148/androidbinary/apk"
)

const (
	pmTimeout      = 20 * time.Second
	maxPackageList = 512
)

// packageEntry is one installed package for one Android user. A package that is
// installed for two users has two entries with different UIDs.
type packageEntry struct {
	Name        string
	Path        string
	VersionCode int64 // -1 when pm did not report one
	UID         int   // -1 when pm did not report one
	UserID      int   // -1 when UID is unknown
	System      bool
}

type packageSnapshot struct {
	Entries map[string][]packageEntry
	Names   []string // unique, sorted
	Locale  string   // device locale, e.g. "en-US"; used for the app label
}

// packageLoader and apkMetaReader are variables so tests can replace them.
var (
	packageLoader = loadPackageSnapshot
	apkMetaReader = readAPKMeta
)

var userInfoRE = regexp.MustCompile(`UserInfo\{(\d+):`)

// loadPackageSnapshot asks pm for every user and merges the results. A package
// installed for several users is kept once per UID, like KernelSU's pm API.
func loadPackageSnapshot(ctx context.Context) (*packageSnapshot, error) {
	ctx, cancel := context.WithTimeout(ctx, pmTimeout)
	defer cancel()

	users := listAndroidUsers(ctx)
	system, sysErr := listSystemPackages(ctx)
	if sysErr != nil {
		log.Printf("axbridge: system package list failed: %v", sysErr)
	}

	snap := &packageSnapshot{
		Entries: make(map[string][]packageEntry),
		Locale:  deviceLocale(ctx),
	}
	var firstErr error
	for _, user := range users {
		entries, err := listPackagesForUser(ctx, user, system)
		if err != nil {
			log.Printf("axbridge: pm list packages --user %d failed: %v", user, err)
			if firstErr == nil {
				firstErr = err
			}
			continue
		}
		for _, entry := range entries {
			snap.Entries[entry.Name] = append(snap.Entries[entry.Name], entry)
		}
	}
	if len(snap.Entries) == 0 {
		if firstErr != nil {
			return nil, fmt.Errorf("pm list packages: %w", firstErr)
		}
		return nil, errors.New("pm list packages returned no packages")
	}

	for name, entries := range snap.Entries {
		sort.Slice(entries, func(i, j int) bool {
			if entries[i].UID != entries[j].UID {
				return entries[i].UID < entries[j].UID
			}
			return entries[i].UserID < entries[j].UserID
		})
		snap.Entries[name] = entries
		snap.Names = append(snap.Names, name)
	}
	sort.Strings(snap.Names)
	return snap, nil
}

func listAndroidUsers(ctx context.Context) []int {
	out, err := runPM(ctx, "list", "users")
	if err != nil {
		// `pm list users` needs MANAGE_USERS. Shell-mode AxBridge can still use
		// user 0, so do not fail the whole package request over it.
		return []int{0}
	}
	ids := parseUserIDs(out)
	if len(ids) == 0 {
		return []int{0}
	}
	sort.Ints(ids)
	return ids
}

func parseUserIDs(out string) []int {
	seen := make(map[int]bool)
	var ids []int
	for _, match := range userInfoRE.FindAllStringSubmatch(out, -1) {
		id, err := strconv.Atoi(match[1])
		if err != nil || seen[id] {
			continue
		}
		seen[id] = true
		ids = append(ids, id)
	}
	return ids
}

// deviceLocale returns the user-visible locale, because APK labels are localized.
// getprop is preferred over a fixed default so labels match the rest of Android.
func deviceLocale(ctx context.Context) string {
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()

	for _, prop := range []string{"persist.sys.locale", "ro.product.locale"} {
		if !fileExists("/system/bin/getprop") {
			break
		}
		cmd := exec.CommandContext(ctx, "/system/bin/getprop", prop)
		cmd.Env = androidEnv()
		out, err := cmd.Output()
		if err != nil {
			continue
		}
		if locale := normalizeLocale(string(out)); locale != "" {
			return locale
		}
	}
	return "en"
}

// normalizeLocale turns "id-ID", "id_ID" or "id" into a two-letter form that
// androidbinary understands. It returns "" for anything it cannot use.
func normalizeLocale(raw string) string {
	parts := strings.Split(strings.ReplaceAll(strings.TrimSpace(raw), "_", "-"), "-")
	if len(parts) == 0 || len(parts[0]) != 2 {
		return ""
	}
	lang := strings.ToLower(parts[0])
	if lang[0] < 'a' || lang[0] > 'z' || lang[1] < 'a' || lang[1] > 'z' {
		return ""
	}
	if len(parts) > 1 && len(parts[1]) == 2 {
		region := strings.ToUpper(parts[1])
		if region[0] >= 'A' && region[0] <= 'Z' && region[1] >= 'A' && region[1] <= 'Z' {
			return lang + "-" + region
		}
	}
	return lang
}

func localeConfig(locale string) *androidbinary.ResTableConfig {
	if locale = normalizeLocale(locale); locale == "" {
		locale = "en"
	}
	config := &androidbinary.ResTableConfig{
		Language: [2]uint8{locale[0], locale[1]},
	}
	if len(locale) == 5 {
		config.Country = [2]uint8{locale[3], locale[4]}
	}
	return config
}

func listSystemPackages(ctx context.Context) (map[string]bool, error) {
	out, err := runPMList(ctx, "list", "packages", "-s")
	if err != nil {
		return nil, err
	}
	set := make(map[string]bool)
	for _, line := range strings.Split(out, "\n") {
		name, _, _, _, ok := parsePackageLine(line)
		if ok {
			set[name] = true
		}
	}
	return set, nil
}

func listPackagesForUser(ctx context.Context, user int, system map[string]bool) ([]packageEntry, error) {
	base := []string{"list", "packages", "--user", strconv.Itoa(user), "-f", "-U"}
	variants := [][]string{
		append(append([]string{}, base...), "--show-versioncode"),
		base,
		{"list", "packages", "--user", strconv.Itoa(user), "-f"},
	}

	var lastErr error
	for _, args := range variants {
		out, err := runPMList(ctx, args...)
		if err != nil {
			lastErr = err
			continue
		}
		entries := parsePackageLines(out, system)
		if len(entries) > 0 {
			return entries, nil
		}
		if lastErr == nil {
			lastErr = errors.New("pm returned no package lines")
		}
	}
	if lastErr == nil {
		lastErr = errors.New("pm list packages failed")
	}
	return nil, lastErr
}

func parsePackageLines(out string, system map[string]bool) []packageEntry {
	var entries []packageEntry
	for _, line := range strings.Split(out, "\n") {
		name, path, versionCode, uid, ok := parsePackageLine(line)
		if !ok {
			continue
		}
		entry := packageEntry{
			Name:        name,
			Path:        path,
			VersionCode: versionCode,
			UID:         uid,
			UserID:      -1,
			System:      isSystemPackage(name, path, system),
		}
		if uid >= 0 {
			entry.UserID = uid / 100000
		}
		entries = append(entries, entry)
	}
	return entries
}

// parsePackageLine understands all these shapes (the path may itself contain
// '=', which is why the package separator is the LAST '='):
//
//	package:/data/app/~~x==/com.foo-y==/base.apk=com.foo versionCode:42 uid:10123
//	package:/system/app/Foo/Foo.apk=com.foo
//	package:com.foo versionCode:42 uid:10123
//	package:com.foo
func parsePackageLine(line string) (name, path string, versionCode int64, uid int, ok bool) {
	line = strings.TrimSpace(strings.TrimSuffix(line, "\r"))
	const prefix = "package:"
	if !strings.HasPrefix(line, prefix) {
		return "", "", 0, 0, false
	}
	rest := strings.TrimPrefix(line, prefix)

	uid = -1
	if i := strings.LastIndex(rest, " uid:"); i >= 0 {
		if v, err := strconv.Atoi(strings.TrimSpace(rest[i+len(" uid:"):])); err == nil {
			uid = v
		}
		rest = rest[:i]
	}

	versionCode = -1
	if i := strings.LastIndex(rest, " versionCode:"); i >= 0 {
		if v, err := strconv.ParseInt(strings.TrimSpace(rest[i+len(" versionCode:"):]), 10, 64); err == nil {
			versionCode = v
		}
		rest = rest[:i]
	}

	if i := strings.LastIndex(rest, "="); i >= 0 {
		path = rest[:i]
		name = rest[i+1:]
	} else {
		name = rest
	}
	name = strings.TrimSpace(name)
	if name == "" || strings.ContainsAny(name, " \t") {
		return "", "", 0, 0, false
	}
	return name, path, versionCode, uid, true
}

func isSystemPackage(name, path string, system map[string]bool) bool {
	if system[name] {
		return true
	}
	for _, prefix := range []string{
		"/system/", "/system_ext/", "/product/", "/vendor/", "/odm/",
		"/apex/", "/vendor_dlkm/", "/odm_dlkm/",
	} {
		if strings.HasPrefix(path, prefix) {
			return true
		}
	}
	return false
}

func runPMList(ctx context.Context, args ...string) (string, error) {
	out, err := runPM(ctx, args...)
	if err != nil {
		return "", err
	}
	trimmed := strings.TrimSpace(out)
	if trimmed != "" && !strings.Contains(out, "package:") &&
		(strings.Contains(trimmed, "Error:") || strings.Contains(trimmed, "Exception occurred")) {
		return "", errors.New(trimmed)
	}
	return out, nil
}

func runPM(ctx context.Context, args ...string) (string, error) {
	cmd := pmCommand(ctx, args...)
	cmd.Env = androidEnv()
	var stdout, stderr strings.Builder
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		msg := strings.TrimSpace(stderr.String())
		if msg == "" {
			msg = strings.TrimSpace(stdout.String())
		}
		if msg == "" {
			msg = err.Error()
		}
		return stdout.String(), fmt.Errorf("%s: %s", strings.Join(args, " "), msg)
	}
	return stdout.String(), nil
}

func pmCommand(ctx context.Context, args ...string) *exec.Cmd {
	if fileExists("/system/bin/cmd") {
		return exec.CommandContext(ctx, "/system/bin/cmd", append([]string{"package"}, args...)...)
	}
	if fileExists("/system/bin/pm") {
		return exec.CommandContext(ctx, "/system/bin/pm", args...)
	}
	return exec.CommandContext(ctx, "pm", args...)
}

func fileExists(path string) bool {
	_, err := os.Stat(path)
	return err == nil
}

func androidEnv() []string {
	path := "/system/bin:/system/xbin:/sbin"
	if current := os.Getenv("PATH"); current != "" {
		path += ":" + current
	}
	env := make([]string, 0, len(os.Environ())+1)
	for _, value := range os.Environ() {
		if strings.HasPrefix(value, "PATH=") {
			continue
		}
		env = append(env, value)
	}
	return append(env, "PATH="+path)
}

// ---------------------------------------------------------------------------
// Package details
// ---------------------------------------------------------------------------

type packageInfo struct {
	PackageName string `json:"packageName"`
	VersionName string `json:"versionName"`
	VersionCode int64  `json:"versionCode"`
	AppLabel    string `json:"appLabel"`
	IsSystem    *bool  `json:"isSystem"`
	UID         *int   `json:"uid"`
	UserID      *int   `json:"userId"`
}

type packageInfoError struct {
	PackageName string `json:"packageName"`
	Error       string `json:"error"`
}

type apkMeta struct {
	Label       string
	VersionName string
	VersionCode int64
}

type apkCacheKey struct {
	Path   string
	Locale string
}

var apkCache struct {
	sync.Mutex
	values map[apkCacheKey]apkMeta
}

func apkMetaForPath(path, locale string) apkMeta {
	if path == "" {
		return apkMeta{}
	}
	key := apkCacheKey{Path: path, Locale: locale}
	apkCache.Lock()
	if meta, ok := apkCache.values[key]; ok {
		apkCache.Unlock()
		return meta
	}
	apkCache.Unlock()

	meta := apkMetaReader(path, locale)

	apkCache.Lock()
	if apkCache.values == nil || len(apkCache.values) > 4096 {
		apkCache.values = make(map[apkCacheKey]apkMeta)
	}
	apkCache.values[key] = meta
	apkCache.Unlock()
	return meta
}

func readAPKMeta(path, locale string) (meta apkMeta) {
	file, err := apk.OpenFile(path)
	if err != nil {
		log.Printf("axbridge: read %s: %v", filepath.Base(path), err)
		return meta
	}
	defer file.Close()

	manifest := file.Manifest()
	if version, err := manifest.VersionName.String(); err == nil {
		meta.VersionName = strings.TrimSpace(version)
	}
	if code, err := manifest.VersionCode.Int32(); err == nil && code >= 0 {
		meta.VersionCode = int64(code)
	}

	// The device locale gives the label Android would show. When the APK has no
	// translation for it, the empty config selects the default resources. Only
	// then fall back to nil; nil matches the first translation it finds, which
	// can be an unrelated language.
	label, err := file.Label(localeConfig(locale))
	if err != nil || strings.TrimSpace(label) == "" {
		label, err = file.Label(&androidbinary.ResTableConfig{})
	}
	if err != nil || strings.TrimSpace(label) == "" {
		label, err = file.Label(nil)
	}
	if err == nil {
		meta.Label = strings.TrimSpace(label)
	}
	return meta
}

// buildPackageInfos follows KernelSU's contract: input package order, one entry
// per UID, UIDs ascending. A package that cannot be found yields an error entry.
func buildPackageInfos(snap *packageSnapshot, packages []string) []any {
	result := make([]any, 0, len(packages))
	for _, name := range packages {
		entries := snap.Entries[name]
		if len(entries) == 0 {
			result = append(result, packageInfoError{
				PackageName: name,
				Error:       "Package not found or inaccessible",
			})
			continue
		}
		for _, entry := range entries {
			meta := apkMetaForPath(entry.Path, snap.Locale)
			versionName := meta.VersionName
			versionCode := entry.VersionCode
			if versionCode < 0 {
				versionCode = meta.VersionCode
			}
			if versionCode < 0 {
				versionCode = 0
			}
			label := meta.Label
			if label == "" {
				label = entry.Name
			}

			isSystem := entry.System
			info := packageInfo{
				PackageName: entry.Name,
				VersionName: versionName,
				VersionCode: versionCode,
				AppLabel:    label,
				IsSystem:    &isSystem,
			}
			if entry.UID >= 0 {
				uid := entry.UID
				userID := entry.UID / 100000
				info.UID = &uid
				info.UserID = &userID
			}
			result = append(result, info)
		}
	}
	return result
}

func filterPackageNames(snap *packageSnapshot, typ string) []string {
	typ = strings.ToLower(strings.TrimSpace(typ))
	names := make([]string, 0, len(snap.Names))
	for _, name := range snap.Names {
		system := false
		for _, entry := range snap.Entries[name] {
			if entry.System {
				system = true
				break
			}
		}
		switch typ {
		case "system":
			if !system {
				continue
			}
		case "user":
			if system {
				continue
			}
		}
		names = append(names, name)
	}
	return names
}

// ---------------------------------------------------------------------------
// HTTP handlers
// ---------------------------------------------------------------------------

type packagesListReq struct {
	Type string `json:"type"`
}

type packagesInfoReq struct {
	Packages packageNames `json:"packages"`
}

// packageNames accepts either a JSON string or an array of strings, matching
// the two forms of the KernelSU getPackagesInfo helper.
type packageNames []string

func (p *packageNames) UnmarshalJSON(data []byte) error {
	var list []string
	if err := json.Unmarshal(data, &list); err == nil {
		*p = list
		return nil
	}
	var one string
	if err := json.Unmarshal(data, &one); err == nil {
		*p = []string{one}
		return nil
	}
	return errors.New("packages must be a string or an array of strings")
}

func doPackagesList(w http.ResponseWriter, r *http.Request) {
	var req packagesListReq
	if !readJSON(w, r, &req) {
		return
	}
	snap, err := packageLoader(r.Context())
	if err != nil {
		log.Printf("axbridge: package list: %v", err)
		http.Error(w, "package information unavailable", http.StatusBadGateway)
		return
	}
	writeJSON(w, http.StatusOK, filterPackageNames(snap, req.Type))
}

func doPackagesInfo(w http.ResponseWriter, r *http.Request) {
	var req packagesInfoReq
	if !readJSON(w, r, &req) {
		return
	}
	if len(req.Packages) > maxPackageList {
		http.Error(w, "too many packages", http.StatusBadRequest)
		return
	}
	snap, err := packageLoader(r.Context())
	if err != nil {
		log.Printf("axbridge: package info: %v", err)
		http.Error(w, "package information unavailable", http.StatusBadGateway)
		return
	}
	writeJSON(w, http.StatusOK, buildPackageInfos(snap, req.Packages))
}
