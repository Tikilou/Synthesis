.PHONY: build check check-tools check-ui shaders
build:
	cargo build --locked --release
check:
	@for script in run.sh build-release.sh build-deb.sh build-appimage.sh tools/*.sh; do bash -n "$$script" || exit; done
	cargo fmt --all -- --check
	cargo check --locked --all-targets --all-features
	cargo check --locked --all-targets --no-default-features
	python3 tools/test_isolated.py --all-features -- --test-threads=1
	cargo clippy --locked --all-targets --all-features -- -D warnings
	python3 tools/check_repository.py
check-tools:
	python3 tools/check_repository.py
shaders:
	./tools/build_shaders.sh

check-ui:
	./tools/test_ui.sh
