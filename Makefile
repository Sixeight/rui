.PHONY: install pbt tla lean verify

install:
	cargo install --path .

pbt:
	cargo test -p rui-core proptests
	cargo test -p rui-core lookup_ci_annotations_matches_linear_scan
	cargo test -p rui-tui proptests

tla:
	./scripts/verify-tla.sh

lean:
	./scripts/verify-lean.sh

verify: pbt tla lean
