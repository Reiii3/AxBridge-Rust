// CLI entry point and daemon helpers.
//
// The same binary can run the server in the foreground (legacy flags), or act
// as a small service manager for plugins that embed it:
//
//	axbridge start -port 8787 -origins https://example.com
//	axbridge status | token | url | stop
package main

import (
	"errors"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"
)

// version is set at build time: -ldflags "-X main.version=v1.2.3".
var version = "dev"

const (
	defaultAddr   = "127.0.0.1:8787"
	dataDirName   = "axbridge-data"
	lastDataName  = ".axbridge-last-data"
	startTimeout  = 6 * time.Second
	stopTimeout   = 5 * time.Second
	healthTimeout = 700 * time.Millisecond
)

type serverFlags struct {
	addr      string
	origins   string
	tokenFile string
	pidFile   string
	dataDir   string
	port      int
	force     bool
	withToken bool

	// addrSet is true when -addr or -port was given. Without it, start/status/
	// token/url reuse the address saved in <data-dir>/addr.
	addrSet bool
}

type runtimeConfig struct {
	addr      string
	dataDir   string
	tokenFile string
	pidFile   string
	logFile   string
	origins   string
}

func main() {
	os.Exit(run(os.Args[1:]))
}

// run dispatches a command. It returns the process exit code instead of
// calling os.Exit so tests can call it.
func run(args []string) int {
	if len(args) == 0 {
		// Backwards compatible: no subcommand means "serve in the foreground".
		return cmdServe(nil)
	}
	switch args[0] {
	case "help", "-h", "-help", "--help":
		return cmdHelp(args[1:])
	case "version", "-v", "-V", "--version":
		fmt.Printf("axbridge %s\n", version)
		return 0
	case "serve", "run":
		return cmdServe(args[1:])
	case "start":
		return cmdStart(args[1:])
	case "stop":
		return cmdStop(args[1:])
	case "restart":
		return cmdRestart(args[1:])
	case "status":
		return cmdStatus(args[1:])
	case "token":
		return cmdToken(args[1:])
	case "url":
		return cmdURL(args[1:])
	default:
		if strings.HasPrefix(args[0], "-") {
			// Legacy: "axbridge -addr ... -token-file ..." starts the server.
			return cmdServe(args)
		}
		fmt.Fprintf(os.Stderr, "axbridge: unknown command %q\n\n", args[0])
		printUsage(os.Stderr)
		return 2
	}
}

// parseServerFlags parses the flags shared by all commands. The second return
// value is >= 0 when the caller should exit immediately (help or bad flags).
func parseServerFlags(name string, args []string) (*serverFlags, int) {
	f := &serverFlags{}
	fs := flag.NewFlagSet("axbridge "+name, flag.ContinueOnError)
	fs.SetOutput(os.Stderr)
	fs.StringVar(&f.addr, "addr", defaultAddr, "listen address (keep it on loopback)")
	fs.StringVar(&f.origins, "origins", os.Getenv("AXBRIDGE_ORIGINS"),
		"comma-separated allowed browser origins, e.g. https://app.example.com")
	fs.IntVar(&f.port, "port", 0, "listen port on 127.0.0.1 (shorthand for -addr)")
	fs.StringVar(&f.tokenFile, "token-file", "", "where the token is stored (default <data-dir>/token)")
	fs.StringVar(&f.pidFile, "pid-file", "", "where the pid is written (default <data-dir>/axbridge.pid)")
	fs.StringVar(&f.dataDir, "data-dir", os.Getenv("AXBRIDGE_DATA"),
		"runtime folder (default: last one used by start, else <binary-dir>/"+dataDirName+")")
	fs.BoolVar(&f.force, "force", false, "stop even when the pid does not look like this binary")
	fs.BoolVar(&f.withToken, "with-token", false, "url: append #token=...")
	fs.Usage = func() {
		fmt.Fprintf(fs.Output(), "Usage: axbridge %s [flags]\n", name)
		fs.PrintDefaults()
	}

	if err := fs.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return nil, 0
		}
		return nil, 2
	}
	if fs.NArg() != 0 {
		fmt.Fprintf(os.Stderr, "axbridge %s: unexpected argument %q\n", name, fs.Arg(0))
		return nil, 2
	}
	fs.Visit(func(fl *flag.Flag) {
		if fl.Name == "addr" {
			f.addrSet = true
		}
	})
	if f.port != 0 {
		if f.port < 1 || f.port > 65535 {
			fmt.Fprintf(os.Stderr, "axbridge %s: invalid port %d\n", name, f.port)
			return nil, 2
		}
		if f.addrSet {
			fmt.Fprintf(os.Stderr, "axbridge %s: use either -addr or -port, not both\n", name)
			return nil, 2
		}
		f.addr = "127.0.0.1:" + strconv.Itoa(f.port)
		f.addrSet = true
	}
	return f, -1
}

func printUsage(w io.Writer) {
	fmt.Fprintf(w, `AxBridge %s - local HTTP bridge for AxManager/KernelSU

Usage:
  axbridge [flags]                 run the server in the foreground (legacy)
  axbridge serve [flags]           run the server in the foreground
  axbridge start [flags]           start the server in the background
  axbridge stop [flags]            stop the background server
  axbridge restart [flags]         stop, then start
  axbridge status [flags]          print running/stopped
  axbridge token [flags]           print the bearer token
  axbridge url [flags]             print the server URL
  axbridge version                 print the version
  axbridge help                    show this help

Common flags:
  -addr 127.0.0.1:8787   listen address (keep it on loopback)
  -port 0                shorthand for -addr 127.0.0.1:<port>
  -origins LIST          comma-separated allowed browser origins
  -data-dir DIR          runtime folder (default: <binary-dir>/%s)
  -token-file FILE       token path (default: <data-dir>/token)
  -pid-file FILE         pid path (default: <data-dir>/axbridge.pid)
  -force                 stop even when the pid is not this binary
  -with-token            url only: append #token=...

Environment:
  AXBRIDGE_DATA          default data folder
  AXBRIDGE_ORIGINS       default allowed origins
  AXBRIDGE_TOKEN         use this token instead of reading/generating one

Examples:
  axbridge start -port 8899 -data-dir /path/to/data -origins https://app.example.com
  axbridge status -data-dir /path/to/data   # always repeat the same -data-dir
  axbridge token -data-dir /path/to/data
  axbridge url -data-dir /path/to/data -with-token
  axbridge stop -data-dir /path/to/data
`, version, dataDirName)
}

func cmdHelp(args []string) int {
	if len(args) == 0 {
		printUsage(os.Stdout)
		return 0
	}
	switch args[0] {
	case "serve", "run", "start", "stop", "restart", "status", "token", "url":
		_, exit := parseServerFlags(args[0], []string{"-h"})
		return exit
	case "version", "help":
		printUsage(os.Stdout)
		return 0
	default:
		fmt.Fprintf(os.Stderr, "axbridge: unknown command %q\n\n", args[0])
		printUsage(os.Stderr)
		return 2
	}
}

func cmdServe(args []string) int {
	f, exit := parseServerFlags("serve", args)
	if exit >= 0 {
		return exit
	}
	cfg, err := resolveServeConfig(f)
	if err != nil {
		fmt.Fprintf(os.Stderr, "axbridge serve: %v\n", err)
		return 1
	}
	return serve(cfg)
}

func cmdStart(args []string) int {
	f, exit := parseServerFlags("start", args)
	if exit >= 0 {
		return exit
	}
	cfg, err := resolveStartConfig(f)
	if err != nil {
		fmt.Fprintf(os.Stderr, "axbridge start: %v\n", err)
		return 1
	}
	return startConfig(cfg)
}

func cmdStop(args []string) int {
	f, exit := parseServerFlags("stop", args)
	if exit >= 0 {
		return exit
	}
	cfg, err := resolveControlConfig(f)
	if err != nil {
		fmt.Fprintf(os.Stderr, "axbridge stop: %v\n", err)
		return 1
	}
	return stopConfig(cfg, f.force)
}

func cmdRestart(args []string) int {
	f, exit := parseServerFlags("restart", args)
	if exit >= 0 {
		return exit
	}
	cfg, err := resolveStartConfig(f)
	if err != nil {
		fmt.Fprintf(os.Stderr, "axbridge restart: %v\n", err)
		return 1
	}
	if code := stopConfig(cfg, f.force); code != 0 {
		return code
	}
	return startConfig(cfg)
}

func cmdStatus(args []string) int {
	f, exit := parseServerFlags("status", args)
	if exit >= 0 {
		return exit
	}
	cfg, err := resolveControlConfig(f)
	if err != nil {
		fmt.Fprintf(os.Stderr, "axbridge status: %v\n", err)
		return 1
	}
	pid, err := readPID(cfg.pidFile)
	if err != nil || !pidAlive(pid) {
		fmt.Println("stopped")
		fmt.Fprintf(os.Stderr, "axbridge status: no running server found in %s (pass the same -data-dir used with start)\n", cfg.dataDir)
		return 3
	}
	fmt.Printf("running (pid %d) %s\n", pid, displayURL(cfg.addr))
	return 0
}

func cmdToken(args []string) int {
	f, exit := parseServerFlags("token", args)
	if exit >= 0 {
		return exit
	}
	cfg, err := resolveControlConfig(f)
	if err != nil {
		fmt.Fprintf(os.Stderr, "axbridge token: %v\n", err)
		return 1
	}
	tok, ok := readToken(cfg.tokenFile)
	if !ok {
		fmt.Fprintf(os.Stderr, "axbridge token: no token in %s (start the server first; pass the same -data-dir used with start)\n", cfg.tokenFile)
		return 1
	}
	fmt.Println(tok)
	return 0
}

func cmdURL(args []string) int {
	f, exit := parseServerFlags("url", args)
	if exit >= 0 {
		return exit
	}
	cfg, err := resolveControlConfig(f)
	if err != nil {
		fmt.Fprintf(os.Stderr, "axbridge url: %v\n", err)
		return 1
	}
	u := displayURL(cfg.addr)
	if f.withToken {
		tok, ok := readToken(cfg.tokenFile)
		if !ok {
			fmt.Fprintf(os.Stderr, "axbridge url: no token in %s (start the server first)\n", cfg.tokenFile)
			return 1
		}
		u += "#token=" + tok
	}
	fmt.Println(u)
	return 0
}

// resolveServeConfig keeps the original foreground behavior when no data-dir
// is given (token in the current folder, no pid file, origins only from flags
// or the environment). With a data-dir it also reads <data-dir>/origins.
func resolveServeConfig(f *serverFlags) (*runtimeConfig, error) {
	cfg := &runtimeConfig{
		tokenFile: f.tokenFile,
		pidFile:   f.pidFile,
		origins:   f.origins,
	}
	if f.dataDir != "" {
		dir, err := absPath(f.dataDir)
		if err != nil {
			return nil, err
		}
		cfg.dataDir = dir
		if cfg.tokenFile == "" {
			cfg.tokenFile = filepath.Join(dir, "token")
		}
		if cfg.pidFile == "" {
			cfg.pidFile = filepath.Join(dir, "axbridge.pid")
		}
		if cfg.origins == "" {
			cfg.origins = readOriginsFile(filepath.Join(dir, "origins"))
		}
		cfg.logFile = filepath.Join(dir, "axbridge.log")
		if err := os.MkdirAll(dir, 0o700); err != nil {
			return nil, err
		}
		rememberDataDir(dir)
	}
	if cfg.tokenFile == "" {
		cfg.tokenFile = "token"
	}
	addr, err := addrFor(f, cfg.dataDir)
	if err != nil {
		return nil, err
	}
	cfg.addr = addr
	if cfg.tokenFile, err = absPath(cfg.tokenFile); err != nil {
		return nil, err
	}
	if err := ensureParent(cfg.tokenFile); err != nil {
		return nil, err
	}
	if cfg.pidFile != "" {
		if cfg.pidFile, err = absPath(cfg.pidFile); err != nil {
			return nil, err
		}
		if err := ensureParent(cfg.pidFile); err != nil {
			return nil, err
		}
	}
	return cfg, nil
}

func resolveStartConfig(f *serverFlags) (*runtimeConfig, error) {
	cfg, err := resolveControlConfig(f)
	if err != nil {
		return nil, err
	}
	if cfg.origins == "" {
		cfg.origins = readOriginsFile(filepath.Join(cfg.dataDir, "origins"))
	}
	if f.origins != "" {
		cfg.origins = f.origins
	}
	cfg.logFile = filepath.Join(cfg.dataDir, "axbridge.log")
	if err := os.MkdirAll(cfg.dataDir, 0o700); err != nil {
		return nil, err
	}
	rememberDataDir(cfg.dataDir)
	if err := ensureParent(cfg.tokenFile); err != nil {
		return nil, err
	}
	if err := ensureParent(cfg.pidFile); err != nil {
		return nil, err
	}
	return cfg, nil
}

// resolveControlConfig resolves paths for stop/status/token/url. It never
// creates the data folder.
func resolveControlConfig(f *serverFlags) (*runtimeConfig, error) {
	dir := f.dataDir
	var err error
	if dir == "" {
		dir, err = defaultDataDir()
		if err != nil {
			return nil, err
		}
	} else if dir, err = absPath(dir); err != nil {
		return nil, err
	}
	cfg := &runtimeConfig{
		dataDir:   dir,
		tokenFile: f.tokenFile,
		pidFile:   f.pidFile,
	}
	if cfg.tokenFile == "" {
		cfg.tokenFile = filepath.Join(dir, "token")
	} else if cfg.tokenFile, err = absPath(cfg.tokenFile); err != nil {
		return nil, err
	}
	if cfg.pidFile == "" {
		cfg.pidFile = filepath.Join(dir, "axbridge.pid")
	} else if cfg.pidFile, err = absPath(cfg.pidFile); err != nil {
		return nil, err
	}
	cfg.addr, err = addrFor(f, dir)
	if err != nil {
		return nil, err
	}
	cfg.logFile = filepath.Join(dir, "axbridge.log")
	return cfg, nil
}

func addrFor(f *serverFlags, dataDir string) (string, error) {
	addr := f.addr
	if !f.addrSet && dataDir != "" {
		if s := savedAddr(dataDir); s != "" {
			addr = s
		}
	}
	return normalizeAddr(addr)
}

// savedAddr returns the listen address stored by the last start/serve in
// this data dir, or "" when there is none.
func savedAddr(dataDir string) string {
	if dataDir == "" {
		return ""
	}
	b, err := os.ReadFile(filepath.Join(dataDir, "addr"))
	if err != nil {
		return ""
	}
	return strings.TrimSpace(string(b))
}

func normalizeAddr(addr string) (string, error) {
	addr = strings.TrimSpace(addr)
	if addr == "" {
		addr = defaultAddr
	}
	if !strings.Contains(addr, ":") {
		if _, err := strconv.Atoi(addr); err == nil {
			addr = "127.0.0.1:" + addr
		} else {
			return "", fmt.Errorf("listen address %q needs a port", addr)
		}
	}
	host, port, err := net.SplitHostPort(addr)
	if err != nil {
		return "", fmt.Errorf("invalid listen address %q: %v", addr, err)
	}
	if port == "" {
		return "", fmt.Errorf("invalid listen address %q: missing port", addr)
	}
	if _, err := strconv.Atoi(port); err != nil {
		return "", fmt.Errorf("invalid listen address %q: port must be a number", addr)
	}
	return net.JoinHostPort(host, port), nil
}

func defaultDataDir() (string, error) {
	if d := os.Getenv("AXBRIDGE_DATA"); d != "" {
		return absPath(d)
	}
	exe, err := os.Executable()
	if err != nil {
		return "", err
	}
	if exe, err = absPath(exe); err != nil {
		return "", err
	}
	exeDir := filepath.Dir(exe)
	// Fall back to the data dir last used by start/serve with this binary.
	// Without this, `start -data-dir X` followed by a bare `status` looks in
	// the default folder and wrongly reports "stopped". Scripts should still
	// pass -data-dir explicitly on every command.
	if d := readLastDataDirFrom(exeDir); d != "" {
		return d, nil
	}
	return filepath.Join(exeDir, dataDirName), nil
}

// readLastDataDirFrom reads the pointer file that rememberDataDir writes
// next to the binary. Only absolute paths are trusted.
func readLastDataDirFrom(exeDir string) string {
	b, err := os.ReadFile(filepath.Join(exeDir, lastDataName))
	if err != nil {
		return ""
	}
	d := strings.TrimSpace(string(b))
	if d == "" || !filepath.IsAbs(d) {
		return ""
	}
	return filepath.Clean(d)
}

func writeLastDataDirTo(exeDir, dataDir string) {
	if exeDir == "" || dataDir == "" {
		return
	}
	_ = os.WriteFile(filepath.Join(exeDir, lastDataName), []byte(dataDir+"\n"), 0o644)
}

// rememberDataDir makes dataDir the default for later status/token/url/stop
// calls made through this same binary path. Best effort: a read-only binary
// folder simply keeps the old behavior.
func rememberDataDir(dataDir string) {
	exe, err := os.Executable()
	if err != nil {
		return
	}
	if exe, err = absPath(exe); err != nil {
		return
	}
	writeLastDataDirTo(filepath.Dir(exe), dataDir)
}

func absPath(p string) (string, error) {
	if p == "" {
		return "", nil
	}
	return filepath.Abs(p)
}

func ensureParent(path string) error {
	if path == "" {
		return nil
	}
	return os.MkdirAll(filepath.Dir(path), 0o700)
}

func readOriginsFile(path string) string {
	b, err := os.ReadFile(path)
	if err != nil {
		return ""
	}
	var out []string
	for _, line := range strings.Split(string(b), "\n") {
		line = strings.TrimSpace(strings.TrimSuffix(line, "\r"))
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		out = append(out, line)
	}
	return strings.Join(out, ",")
}

func readToken(path string) (string, bool) {
	if t := os.Getenv("AXBRIDGE_TOKEN"); t != "" {
		return t, true
	}
	b, err := os.ReadFile(path)
	if err != nil {
		return "", false
	}
	t := strings.TrimSpace(string(b))
	if len(t) < 32 {
		return "", false
	}
	return t, true
}

func displayURL(addr string) string {
	host, port, err := net.SplitHostPort(addr)
	if err != nil {
		return "http://" + addr
	}
	switch host {
	case "", "0.0.0.0", "::", "[::]":
		host = "127.0.0.1"
	}
	return "http://" + net.JoinHostPort(host, port)
}

// healthURL always talks to IPv4 loopback for the wildcard/empty host cases.
// The server only accepts 127.0.0.1/localhost host headers, so this is also
// what the daemon start health check must use.
func healthURL(addr string) string {
	host, port, err := net.SplitHostPort(addr)
	if err != nil {
		return displayURL(addr)
	}
	switch host {
	case "", "0.0.0.0", "::", "[::]", "localhost", "::1":
		host = "127.0.0.1"
	}
	return "http://" + net.JoinHostPort(host, port)
}

func readPID(path string) (int, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return 0, err
	}
	pid, err := strconv.Atoi(strings.TrimSpace(string(b)))
	if err != nil || pid <= 0 {
		return 0, fmt.Errorf("invalid pid file %s", path)
	}
	return pid, nil
}

func pidAlive(pid int) bool {
	err := syscall.Kill(pid, 0)
	return err == nil || err == syscall.EPERM
}

// processMatches prevents a stale pid file from killing an unrelated process.
func processMatches(pid int) bool {
	self, err := os.Executable()
	if err != nil {
		return false
	}
	self, _ = filepath.EvalSymlinks(self)
	self = filepath.Clean(self)

	if b, err := os.ReadFile(fmt.Sprintf("/proc/%d/cmdline", pid)); err == nil {
		cmd := strings.SplitN(string(b), "\x00", 2)[0]
		if cmd != "" {
			if resolved, err := filepath.EvalSymlinks(cmd); err == nil {
				cmd = resolved
			}
			if filepath.Clean(cmd) == self {
				return true
			}
		}
	}
	if target, err := filepath.EvalSymlinks(fmt.Sprintf("/proc/%d/exe", pid)); err == nil {
		return filepath.Clean(target) == self
	}
	return false
}

func stopConfig(cfg *runtimeConfig, force bool) int {
	pid, err := readPID(cfg.pidFile)
	if err != nil {
		// Not running in this data dir, or a stale/hand-edited pid file.
		// Either way there is nothing to stop here.
		fmt.Println("stopped")
		fmt.Fprintf(os.Stderr, "axbridge stop: no pid file in %s (pass the same -data-dir used with start)\n", cfg.dataDir)
		return 0
	}
	if !pidAlive(pid) {
		os.Remove(cfg.pidFile)
		fmt.Println("stopped")
		return 0
	}
	if !force && !processMatches(pid) {
		fmt.Fprintf(os.Stderr, "axbridge stop: pid %d does not look like this binary; use -force to stop it anyway\n", pid)
		return 1
	}
	if err := syscall.Kill(pid, syscall.SIGTERM); err != nil && err != syscall.ESRCH {
		fmt.Fprintf(os.Stderr, "axbridge stop: %v\n", err)
		return 1
	}
	deadline := time.Now().Add(stopTimeout)
	for pidAlive(pid) && time.Now().Before(deadline) {
		time.Sleep(100 * time.Millisecond)
	}
	if pidAlive(pid) {
		_ = syscall.Kill(pid, syscall.SIGKILL)
		deadline = time.Now().Add(time.Second)
		for pidAlive(pid) && time.Now().Before(deadline) {
			time.Sleep(50 * time.Millisecond)
		}
	}
	os.Remove(cfg.pidFile)
	fmt.Println("stopped")
	return 0
}

func startConfig(cfg *runtimeConfig) int {
	if pid, err := readPID(cfg.pidFile); err == nil && pidAlive(pid) {
		if processMatches(pid) {
			// Report the address the running server actually saved, not the
			// one requested this time: a second start with a different port
			// does not move the running server.
			addr := cfg.addr
			if s := savedAddr(cfg.dataDir); s != "" {
				addr = s
				if s != cfg.addr {
					fmt.Fprintf(os.Stderr, "axbridge start: already running on %s; stop it first to change the address\n", displayURL(s))
				}
			}
			fmt.Printf("already running (pid %d)\n", pid)
			fmt.Printf("url: %s\n", displayURL(addr))
			return 0
		}
		// A recycled PID. Do not touch that process; drop the stale file.
		os.Remove(cfg.pidFile)
	}

	if err := os.WriteFile(filepath.Join(cfg.dataDir, "addr"), []byte(cfg.addr+"\n"), 0o644); err != nil {
		fmt.Fprintf(os.Stderr, "axbridge start: %v\n", err)
		return 1
	}
	exe, err := os.Executable()
	if err != nil {
		fmt.Fprintf(os.Stderr, "axbridge start: %v\n", err)
		return 1
	}
	if exe, err = absPath(exe); err != nil {
		fmt.Fprintf(os.Stderr, "axbridge start: %v\n", err)
		return 1
	}
	logf, err := os.OpenFile(cfg.logFile, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		fmt.Fprintf(os.Stderr, "axbridge start: %v\n", err)
		return 1
	}
	defer logf.Close()

	childArgs := []string{
		"serve",
		"-addr", cfg.addr,
		"-data-dir", cfg.dataDir,
		"-token-file", cfg.tokenFile,
		"-pid-file", cfg.pidFile,
	}
	if cfg.origins != "" {
		childArgs = append(childArgs, "-origins", cfg.origins)
	}
	cmd := exec.Command(exe, childArgs...)
	cmd.Dir = cfg.dataDir
	cmd.Stdout = logf
	cmd.Stderr = logf
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	if err := cmd.Start(); err != nil {
		fmt.Fprintf(os.Stderr, "axbridge start: %v\n", err)
		return 1
	}

	done := make(chan struct{})
	go func() {
		_ = cmd.Wait()
		close(done)
	}()

	if err := waitHealthy(cfg.addr, done); err == nil {
		// Another server may already be answering on this port while ours
		// failed to bind and exited. waitHealthy checks `done` each round,
		// but a healthy reply can race the child's exit, so check again.
		select {
		case <-done:
			err = errors.New("server exited before becoming healthy (address already in use?)")
		default:
		}
	}
	if err != nil {
		select {
		case <-done:
		default:
			_ = cmd.Process.Signal(syscall.SIGTERM)
			select {
			case <-done:
			case <-time.After(2 * time.Second):
				_ = cmd.Process.Kill()
				<-done
			}
		}
		os.Remove(cfg.pidFile)
		fmt.Fprintf(os.Stderr, "axbridge start: %v\n", err)
		if tail := tailFile(cfg.logFile, 8); tail != "" {
			fmt.Fprintln(os.Stderr, tail)
		}
		return 1
	}

	fmt.Printf("started (pid %d)\n", cmd.Process.Pid)
	fmt.Printf("url: %s\n", displayURL(cfg.addr))
	fmt.Printf("data: %s\n", cfg.dataDir)
	return 0
}

func waitHealthy(addr string, done <-chan struct{}) error {
	url := healthURL(addr) + "/health"
	client := &http.Client{Timeout: healthTimeout}
	deadline := time.Now().Add(startTimeout)
	for {
		select {
		case <-done:
			return errors.New("server exited before becoming healthy")
		default:
		}
		resp, err := client.Get(url)
		if err == nil {
			io.Copy(io.Discard, resp.Body)
			resp.Body.Close()
			if resp.StatusCode == http.StatusOK {
				return nil
			}
		}
		if time.Now().After(deadline) {
			return fmt.Errorf("server did not answer on %s within %s", url, startTimeout)
		}
		time.Sleep(100 * time.Millisecond)
	}
}

func tailFile(path string, n int) string {
	b, err := os.ReadFile(path)
	if err != nil || len(b) == 0 {
		return ""
	}
	lines := strings.Split(strings.TrimRight(string(b), "\r\n"), "\n")
	if len(lines) > n {
		lines = lines[len(lines)-n:]
	}
	return strings.Join(lines, "\n")
}

func serve(cfg *runtimeConfig) int {
	origins = map[string]bool{}
	hosts = map[string]bool{}

	for _, o := range strings.Split(cfg.origins, ",") {
		if o = strings.TrimSpace(o); o != "" {
			origins[strings.TrimRight(o, "/")] = true
		}
	}
	token = loadToken(cfg.tokenFile)
	if cfg.pidFile != "" {
		if err := os.WriteFile(cfg.pidFile, []byte(strconv.Itoa(os.Getpid())+"\n"), 0o600); err != nil {
			log.Printf("axbridge: cannot write pid file: %v", err)
			return 1
		}
		defer removeOwnPID(cfg.pidFile)
	}
	if cfg.dataDir != "" {
		_ = os.WriteFile(filepath.Join(cfg.dataDir, "addr"), []byte(cfg.addr+"\n"), 0o644)
	}

	_, port, err := net.SplitHostPort(cfg.addr)
	if err != nil {
		log.Printf("axbridge: bad listen address: %v", err)
		return 1
	}
	// Only loopback names are ever served, whatever the bind address is.
	// A Host header for a real LAN name (or a rebinding domain) is refused.
	for _, h := range []string{"127.0.0.1:" + port, "localhost:" + port} {
		hosts[h] = true
		origins["http://"+h] = true // the built-in test page talks to itself
	}

	log.Printf("listening on http://%s  (token in %s)  origins=%d", cfg.addr, cfg.tokenFile, len(origins))
	srv := &http.Server{
		Addr:              cfg.addr,
		Handler:           http.HandlerFunc(handle),
		ReadHeaderTimeout: 5 * time.Second,
		// No global WriteTimeout: each handler sets its own deadline (spawn streams for longer).
	}
	if err := srv.ListenAndServe(); err != nil {
		log.Printf("axbridge: %v", err)
		return 1
	}
	return 0
}

func removeOwnPID(path string) {
	if path == "" {
		return
	}
	b, err := os.ReadFile(path)
	if err == nil && strings.TrimSpace(string(b)) == strconv.Itoa(os.Getpid()) {
		os.Remove(path)
	}
}
