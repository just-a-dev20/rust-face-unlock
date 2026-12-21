ZOO := https://media.githubusercontent.com/media/opencv/opencv_zoo/48b10fa505aeb51fbd127fc60a5c660040e823b7/models
YUNET := face_detection_yunet_2023mar.onnx
SFACE := face_recognition_sface_2021dec.onnx
BIN := $(DESTDIR)/usr/local/bin
SHARE := $(DESTDIR)/usr/local/share/rust-face-unlock
PAM := $(DESTDIR)/etc/pam.d/kde-face

.PHONY: build models check-models install install-pam uninstall-pam uninstall
build:
	cargo build --locked --release

models: models/$(YUNET) models/$(SFACE)
	$(MAKE) check-models

models/$(YUNET): DIR := face_detection_yunet
models/$(SFACE): DIR := face_recognition_sface
models/$(YUNET) models/$(SFACE):
	mkdir -p models
	curl --fail --location --retry 3 --proto '=https' -o "$@.part" "$(ZOO)/$(DIR)/$(@F)"
	mv "$@.part" "$@"

check-models:
	cd models && sha256sum --check ../models.sha256

install: check-models
	install -Dm755 target/release/rust-face-unlock "$(BIN)/rust-face-unlock"
	install -d -m755 "$(SHARE)"
	install -d -m755 "$(DESTDIR)/etc/rust-face-unlock"
	install -m644 models/$(YUNET) models/$(SFACE) "$(SHARE)/"

install-pam:
	test -x "$(BIN)/rust-face-unlock"
	test ! -e "$(PAM)" && test ! -L "$(PAM)"
	test ! -e "$(DESTDIR)/usr/lib/pam.d/kde-face"
	install -Dm644 packaging/kde-face "$(PAM)"

uninstall-pam:
	cmp -s packaging/kde-face-native "$(PAM)" || cmp packaging/kde-face "$(PAM)"
	rm "$(PAM)"

uninstall:
	test ! -e "$(PAM)"
	rm -f "$(BIN)/rust-face-unlock" "$(SHARE)/$(YUNET)" "$(SHARE)/$(SFACE)"
	rmdir "$(SHARE)"
	rmdir --ignore-fail-on-non-empty "$(DESTDIR)/etc/rust-face-unlock"

.PHONY: test-models
test-models: models
	mkdir -p target/fixtures
	for name in david1 david2 100040721_1; do \
		curl -fsSL --proto '=https' --retry 3 -o "target/fixtures/$$name.jpg" \
			"https://raw.githubusercontent.com/opencv/opencv_extra/10e19c33c276d7a5f551120ff3e27e158eb22bea/testdata/cv/face/$$name.jpg" || exit 1; \
	done
	cargo test --locked --release real_models -- --ignored

.PHONY: kcm install-kcm uninstall-kcm
kcm: build
	cmake -S kcm -B target/kcm -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr -DKDE_INSTALL_USE_QT_SYS_PATHS=ON -DCMAKE_SKIP_INSTALL_RPATH=ON
	cmake --build target/kcm

ADMIN := $(DESTDIR)/usr/local/libexec/rust-face-unlock-admin
POLICY := $(DESTDIR)/usr/share/polkit-1/actions/org.rustfaceunlock.policy

install-kcm: install
	install -Dm755 target/release/rust-face-unlock-admin "$(ADMIN)"
	install -Dm644 packaging/org.rustfaceunlock.policy "$(POLICY)"
	cmake --install target/kcm

uninstall-kcm:
	cmake --build target/kcm --target uninstall
	rm -f "$(ADMIN)" "$(POLICY)"

.PHONY: pam install-service uninstall-service
pam: target/release/pam_rust_face_unlock.so

target/release/pam_rust_face_unlock.so: pam/pam_rust_face_unlock.c
	mkdir -p target/release
	$(CC) $(CPPFLAGS) $(CFLAGS) -Wall -Wextra -Werror -O2 -fPIC -shared -Wl,-z,defs,-z,relro,-z,now $(LDFLAGS) -o $@ $< -l:libpam.so.0

install-service: install
	install -Dm755 target/release/pam_rust_face_unlock.so "$(DESTDIR)/usr/local/lib/security/pam_rust_face_unlock.so"
	install -Dm644 packaging/rust-face-unlock.conf "$(DESTDIR)/usr/lib/sysusers.d/rust-face-unlock.conf"
	install -Dm644 -t "$(DESTDIR)/etc/systemd/system/" packaging/rust-face-unlock.service packaging/rust-face-unlock.socket
ifeq ($(DESTDIR),)
	systemd-sysusers rust-face-unlock.conf
	systemctl daemon-reload
	systemctl enable --now rust-face-unlock.socket
	systemctl try-restart rust-face-unlock.service
endif

uninstall-service:
	test ! -e "$(PAM)"
	! grep -qsE 'pam_rust_face_unlock\.so' "$(DESTDIR)/etc/pam.d"/* "$(DESTDIR)/usr/lib/pam.d"/*
ifeq ($(DESTDIR),)
	systemctl disable --now rust-face-unlock.socket
	systemctl stop rust-face-unlock.service
endif
	rm -f "$(DESTDIR)/usr/local/lib/security/pam_rust_face_unlock.so" "$(DESTDIR)/usr/lib/sysusers.d/rust-face-unlock.conf"
	rm -f "$(DESTDIR)/etc/systemd/system/rust-face-unlock.service" "$(DESTDIR)/etc/systemd/system/rust-face-unlock.socket"
ifeq ($(DESTDIR),)
	systemctl daemon-reload
endif
