.PHONY: client client-check e2e load

client:
	scripts/client.sh build

client-check:
	scripts/client.sh check

e2e:
	scripts/e2e.sh

load:
	cargo build --release --examples --bins
	@echo "start the server, then: target/release/examples/load --help"
