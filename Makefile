VERSION := $(shell grep '^version=' plugin/module.prop | cut -d= -f2)
BIN     := plugin/system/bin
GOFLAGS := -trimpath -ldflags="-s -w -X main.version=$(VERSION)"

.PHONY: all host arm64 arm binary zip test docs clean
all: zip

host:   ; go build -o dist/axbridge ./server
arm64:  ; GOOS=linux GOARCH=arm64 CGO_ENABLED=0 go build $(GOFLAGS) -o $(BIN)/axbridge-arm64 ./server
arm:    ; GOOS=linux GOARCH=arm GOARM=7 CGO_ENABLED=0 go build $(GOFLAGS) -o $(BIN)/axbridge-arm ./server
# Standalone CLI binaries for embedding in another plugin (see binary/README.md).
binary: ; mkdir -p binary && GOOS=linux GOARCH=arm64 CGO_ENABLED=0 go build $(GOFLAGS) -o binary/axbridge-arm64 ./server && GOOS=linux GOARCH=arm GOARM=7 CGO_ENABLED=0 go build $(GOFLAGS) -o binary/axbridge-arm ./server
test:   ; go vet ./... && go test ./...
docs:   ; cd docs && npm ci && npm run build
zip: arm64 arm ; sh scripts/package.sh $(VERSION)
clean:  ; rm -rf dist $(BIN)/axbridge-arm $(BIN)/axbridge-arm64 binary/axbridge-arm binary/axbridge-arm64
