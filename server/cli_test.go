package main

import (
	"os"
	"path/filepath"
	"testing"
)

func TestNormalizeAddr(t *testing.T) {
	cases := []struct {
		in      string
		want    string
		wantErr bool
	}{
		{"127.0.0.1:8787", "127.0.0.1:8787", false},
		{"8787", "127.0.0.1:8787", false},
		{"", defaultAddr, false},
		{"localhost:9999", "localhost:9999", false},
		{":9999", ":9999", false},
		{"nope", "", true},
		{"127.0.0.1:", "", true},
		{"127.0.0.1:abc", "", true},
	}
	for _, c := range cases {
		got, err := normalizeAddr(c.in)
		if c.wantErr {
			if err == nil {
				t.Errorf("normalizeAddr(%q): expected error, got %q", c.in, got)
			}
			continue
		}
		if err != nil || got != c.want {
			t.Errorf("normalizeAddr(%q) = %q, %v; want %q", c.in, got, err, c.want)
		}
	}
}

func TestParseServerFlagsPort(t *testing.T) {
	t.Setenv("AXBRIDGE_DATA", "")
	t.Setenv("AXBRIDGE_ORIGINS", "")

	f, exit := parseServerFlags("start", []string{"-port", "8899"})
	if exit != -1 || f == nil {
		t.Fatalf("exit=%d f=%v, want -1 and flags", exit, f)
	}
	if f.addr != "127.0.0.1:8899" || !f.addrSet {
		t.Fatalf("addr=%q addrSet=%v, want 127.0.0.1:8899 true", f.addr, f.addrSet)
	}

	// -addr and -port together are refused.
	if _, exit := parseServerFlags("start", []string{"-addr", "127.0.0.1:1", "-port", "2"}); exit != 2 {
		t.Fatalf("-addr + -port exit=%d, want 2", exit)
	}
	// Out-of-range port.
	if _, exit := parseServerFlags("start", []string{"-port", "70000"}); exit != 2 {
		t.Fatalf("-port 70000 exit=%d, want 2", exit)
	}
	// Positional arguments are refused.
	if _, exit := parseServerFlags("status", []string{"extra"}); exit != 2 {
		t.Fatalf("extra arg exit=%d, want 2", exit)
	}
	// Legacy foreground flags still parse.
	f, exit = parseServerFlags("serve", []string{"-addr", "127.0.0.1:9999", "-token-file", "t"})
	if exit != -1 || f.addr != "127.0.0.1:9999" || f.tokenFile != "t" {
		t.Fatalf("legacy flags: exit=%d f=%+v", exit, f)
	}
}

func TestAddrForUsesSavedAddr(t *testing.T) {
	t.Setenv("AXBRIDGE_DATA", "")
	t.Setenv("AXBRIDGE_ORIGINS", "")
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "addr"), []byte("127.0.0.1:8899\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	f, exit := parseServerFlags("status", nil)
	if exit != -1 {
		t.Fatalf("exit=%d", exit)
	}
	addr, err := addrFor(f, dir)
	if err != nil || addr != "127.0.0.1:8899" {
		t.Fatalf("saved addr = %q, %v; want 127.0.0.1:8899", addr, err)
	}
	// An explicit -port wins over the saved address.
	f, _ = parseServerFlags("status", []string{"-port", "9000"})
	addr, err = addrFor(f, dir)
	if err != nil || addr != "127.0.0.1:9000" {
		t.Fatalf("explicit addr = %q, %v; want 127.0.0.1:9000", addr, err)
	}
}

func TestReadOriginsFile(t *testing.T) {
	dir := t.TempDir()
	p := filepath.Join(dir, "origins")
	if err := os.WriteFile(p, []byte("# comment\nhttps://app.example.com\r\n\nhttp://localhost:5173\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	got := readOriginsFile(p)
	want := "https://app.example.com,http://localhost:5173"
	if got != want {
		t.Fatalf("readOriginsFile = %q, want %q", got, want)
	}
	if got := readOriginsFile(filepath.Join(dir, "missing")); got != "" {
		t.Fatalf("missing file = %q, want empty", got)
	}
}

func TestResolveControlConfigPaths(t *testing.T) {
	t.Setenv("AXBRIDGE_DATA", "")
	t.Setenv("AXBRIDGE_ORIGINS", "")
	dir := t.TempDir()
	f, _ := parseServerFlags("token", []string{"-data-dir", dir, "-port", "8899"})
	cfg, err := resolveControlConfig(f)
	if err != nil {
		t.Fatal(err)
	}
	if cfg.addr != "127.0.0.1:8899" {
		t.Fatalf("addr=%q", cfg.addr)
	}
	if cfg.tokenFile != filepath.Join(dir, "token") {
		t.Fatalf("tokenFile=%q", cfg.tokenFile)
	}
	if cfg.pidFile != filepath.Join(dir, "axbridge.pid") {
		t.Fatalf("pidFile=%q", cfg.pidFile)
	}
	// Control commands must not create the data folder.
	nonexistent := filepath.Join(dir, "nope")
	f, _ = parseServerFlags("status", []string{"-data-dir", nonexistent})
	if _, err := resolveControlConfig(f); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(nonexistent); !os.IsNotExist(err) {
		t.Fatalf("resolveControlConfig created %s", nonexistent)
	}
}

func TestRunVersionHelpAndUnknown(t *testing.T) {
	if code := run([]string{"version"}); code != 0 {
		t.Fatalf("version exit=%d, want 0", code)
	}
	if code := run([]string{"help"}); code != 0 {
		t.Fatalf("help exit=%d, want 0", code)
	}
	if code := run([]string{"bogus-command"}); code != 2 {
		t.Fatalf("unknown exit=%d, want 2", code)
	}
}

func TestLastDataDirPointer(t *testing.T) {
	exeDir := t.TempDir()
	if got := readLastDataDirFrom(exeDir); got != "" {
		t.Fatalf("empty pointer = %q, want \"\"", got)
	}
	want := filepath.Join(t.TempDir(), "runtime")
	writeLastDataDirTo(exeDir, want)
	if got := readLastDataDirFrom(exeDir); got != want {
		t.Fatalf("pointer = %q, want %q", got, want)
	}
	// Relative paths in a hand-edited pointer file are not trusted.
	p := filepath.Join(exeDir, lastDataName)
	if err := os.WriteFile(p, []byte("relative/path\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := readLastDataDirFrom(exeDir); got != "" {
		t.Fatalf("relative pointer = %q, want \"\"", got)
	}
}

func TestSavedAddr(t *testing.T) {
	dir := t.TempDir()
	if got := savedAddr(dir); got != "" {
		t.Fatalf("missing addr file = %q, want \"\"", got)
	}
	if err := os.WriteFile(filepath.Join(dir, "addr"), []byte("127.0.0.1:8899\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := savedAddr(dir); got != "127.0.0.1:8899" {
		t.Fatalf("savedAddr = %q, want 127.0.0.1:8899", got)
	}
	if got := savedAddr(""); got != "" {
		t.Fatalf("empty dir = %q, want \"\"", got)
	}
}

func TestReadPID(t *testing.T) {
	dir := t.TempDir()
	p := filepath.Join(dir, "pid")
	if err := os.WriteFile(p, []byte("12345\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if pid, err := readPID(p); err != nil || pid != 12345 {
		t.Fatalf("readPID = %d, %v; want 12345", pid, err)
	}
	if err := os.WriteFile(p, []byte("not-a-number"), 0o644); err != nil {
		t.Fatal(err)
	}
	if _, err := readPID(p); err == nil {
		t.Fatal("readPID accepted garbage")
	}
}
