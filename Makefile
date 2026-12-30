BRIGHTON_JOBS ?= 4
BRIGHTON_HOST_CC ?= clang
BRIGHTON_HOST_LDFLAGS ?= -fuse-ld=lld

.PHONY: ios-gl-texture-shadow-test ios-gl-count ios-ctl-test pvrtc-test ios-gl-format-test stats-test test net-test core-rust desktop-rust abi-test ios-gl-test ios-gl-host-library ios-gl-bench ios-gl-stream-test ios-gl-shadow-test android

BRIGHTON_NET_SOURCES = $(wildcard core/net/*.c core/net/lwip/src/core/*.c core/net/lwip/src/core/ipv4/*.c)

test: net-test ios-ctl-test pvrtc-test ios-gl-format-test stats-test thread-test frame-test
	cargo test --manifest-path rust/Cargo.toml --workspace
	python3 -B -m unittest discover -s tests -p 'test_*.py'

# pure-rust engine library (brighton-core) staged under build/rust/host/
core-rust:
	bash ./scripts/build_core_rust.sh host

desktop-rust: core-rust
	@mkdir -p build/rust/host
	$(BRIGHTON_HOST_CC) -std=c99 -O2 -Wall -Wextra -Iapp/native -Icore/session -Icore/display \
	    tools/desktop/main.c core/display/brighton_frame.c $(BRIGHTON_GL_SOURCES) \
	    $(BRIGHTON_GPU_LIBS) $(BRIGHTON_HOST_LDFLAGS) build/rust/host/libbrighton_core.a \
	    -lpthread -ldl -lm -o build/rust/host/brighton-desktop

.PHONY: thread-test
thread-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -Icore/jit/include \
	    core/jit/brighton_thread.c tests/thread_test.c -o .build/app-tests/thread-test
	.build/app-tests/thread-test

abi-test: core-rust
	@mkdir -p build/rust/host
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -Icore/session tests/session_abi.c \
	    $(BRIGHTON_HOST_LDFLAGS) build/rust/host/libbrighton_core.a -lpthread -ldl -lm -o build/rust/host/brighton-session-abi
	build/rust/host/brighton-session-abi

android:
	./scripts/build_core_android.sh

# the end to end checks open sockets on 127.0.0.1 and resolve localhost
net-test:
	@mkdir -p .build/net-tests
	$(BRIGHTON_HOST_CC) -std=gnu99 -Wall -Wextra -Werror -DCONNECT_TIMEOUT_MS=1500u -Icore/net -Icore/net/include \
	    -Icore/net/port -Icore/net/lwip/src/include $(BRIGHTON_NET_SOURCES) tests/net_test.c \
	    -lpthread -o .build/net-tests/net-test
	.build/net-tests/net-test

.PHONY: ios-prep
ios-prep:
	PATH="$$HOME/.cargo/bin:$$PATH" CARGO_TARGET_DIR=build/rust/tools-target cargo build --release \
	    --manifest-path rust/Cargo.toml -p brighton-tools --bins
	@mkdir -p build/rust/host
	cp build/rust/tools-target/release/BrightonIOSPrep build/rust/host/BrightonIOSPrep
	cp build/rust/tools-target/release/BrightonDiskTool build/rust/host/BrightonDiskTool

# the full gpu suite exercises ES 3.1, the fallback tests use Mesa ES 3.0
BRIGHTON_GPU_LIBS ?= -lEGL -lGLESv2 -lpthread -lm


# desktop uses the same guest GL driver as the android app
BRIGHTON_GL_SOURCES = $(addprefix app/native/,brighton_egl.c brighton_stats.c brighton_ios_gl.c brighton_ios_gl_transfer.c brighton_ios_gl_extra.c brighton_ios_gl_format.c brighton_pvrtc.c brighton_ios_gl_fixed.c brighton_ios_gl_fixed_program.c)

.PHONY: desktop frame-test
# brighton-desktop links the pure-rust core; the rust cli tools come from ios-prep
desktop: desktop-rust ios-prep

frame-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -Icore/display \
	    core/display/brighton_frame.c tests/frame_test.c -o .build/app-tests/frame-test
	.build/app-tests/frame-test

ios-ctl-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -D_POSIX_C_SOURCE=200809L -Wall -Wextra -Werror -O2 -Iios-tools/brighton_ctl \
	    ios-tools/brighton_ctl/zip.c ios-tools/brighton_ctl/tzif.c tests/ios_ctl_test.c -lz -o .build/app-tests/ios-ctl-test
	.build/app-tests/ios-ctl-test

pvrtc-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native app/native/brighton_pvrtc.c tests/pvrtc_test.c -o .build/app-tests/pvrtc-test
	.build/app-tests/pvrtc-test

ios-gl-format-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native app/native/brighton_ios_gl_format.c tests/ios_gl_format_test.c -o .build/app-tests/ios-gl-format-test
	.build/app-tests/ios-gl-format-test

.PHONY: ios-gl-es30-test
ios-gl-es30-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native -Icore/session \
	    $(BRIGHTON_GL_SOURCES) tests/ios_gl_es30_test.c tests/ios_gl_capabilities.c \
	    -Wl,--wrap=eglQueryString -Wl,--wrap=glGetString $(BRIGHTON_GPU_LIBS) -o .build/app-tests/ios-gl-es30-test
	EGL_PLATFORM=surfaceless MESA_GLES_VERSION_OVERRIDE=3.0 .build/app-tests/ios-gl-es30-test
	EGL_PLATFORM=surfaceless MESA_GLES_VERSION_OVERRIDE=3.0 BRIGHTON_TEST_REUSABLE_SYNC=1 .build/app-tests/ios-gl-es30-test

ios-gl-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native -Icore/session \
	    app/native/brighton_egl.c app/native/brighton_stats.c app/native/brighton_ios_gl.c app/native/brighton_ios_gl_transfer.c app/native/brighton_ios_gl_extra.c app/native/brighton_ios_gl_format.c app/native/brighton_pvrtc.c app/native/brighton_ios_gl_fixed.c app/native/brighton_ios_gl_fixed_program.c tests/ios_gl_gpu_test.c \
	    $(BRIGHTON_GPU_LIBS) -o .build/app-tests/ios-gl-gpu-test
	.build/app-tests/ios-gl-gpu-test

stats-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native app/native/brighton_stats.c tests/stats_test.c -o .build/app-tests/stats-test
	.build/app-tests/stats-test

ios-gl-host-library:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -fPIC -shared -Iapp/native -Icore/session \
	    app/native/brighton_egl.c app/native/brighton_stats.c app/native/brighton_ios_gl.c app/native/brighton_ios_gl_transfer.c app/native/brighton_ios_gl_extra.c app/native/brighton_ios_gl_format.c app/native/brighton_pvrtc.c app/native/brighton_ios_gl_fixed.c app/native/brighton_ios_gl_fixed_program.c tests/ios_gl_frame_probe.c \
	    $(BRIGHTON_GPU_LIBS) -o .build/app-tests/libBrightonGLTest.so

ios-gl-texture-shadow-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native -Icore/session \
	    app/native/brighton_egl.c app/native/brighton_stats.c app/native/brighton_ios_gl.c app/native/brighton_ios_gl_transfer.c app/native/brighton_ios_gl_extra.c app/native/brighton_ios_gl_format.c app/native/brighton_pvrtc.c app/native/brighton_ios_gl_fixed.c app/native/brighton_ios_gl_fixed_program.c tests/ios_gl_texture_shadow_test.c \
	    -Wl,--wrap=glGetIntegerv -Wl,--wrap=glGetTexLevelParameteriv $(BRIGHTON_GPU_LIBS) -o .build/app-tests/ios-gl-texture-shadow-test
	EGL_PLATFORM=surfaceless .build/app-tests/ios-gl-texture-shadow-test

ios-gl-stream-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native -Icore/session \
	    app/native/brighton_egl.c app/native/brighton_stats.c app/native/brighton_ios_gl.c app/native/brighton_ios_gl_transfer.c app/native/brighton_ios_gl_extra.c app/native/brighton_ios_gl_format.c app/native/brighton_pvrtc.c app/native/brighton_ios_gl_fixed.c app/native/brighton_ios_gl_fixed_program.c tests/ios_gl_stream_test.c \
	    $(BRIGHTON_GPU_LIBS) -o .build/app-tests/ios-gl-stream-test
	EGL_PLATFORM=surfaceless .build/app-tests/ios-gl-stream-test

ios-gl-shadow-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native -Icore/session \
	    app/native/brighton_egl.c app/native/brighton_stats.c app/native/brighton_ios_gl.c app/native/brighton_ios_gl_transfer.c app/native/brighton_ios_gl_extra.c app/native/brighton_ios_gl_format.c app/native/brighton_pvrtc.c app/native/brighton_ios_gl_fixed.c app/native/brighton_ios_gl_fixed_program.c tests/ios_gl_shadow_test.c \
	    -DBRIGHTON_WRAPPED_QUERIES -Wl,--wrap=glGetVertexAttribiv -Wl,--wrap=glGetVertexAttribPointerv -Wl,--wrap=glGetBufferParameteriv \
	    $(BRIGHTON_GPU_LIBS) -o .build/app-tests/ios-gl-shadow-test
	EGL_PLATFORM=surfaceless .build/app-tests/ios-gl-shadow-test

comma := ,
BRIGHTON_GL_WRAPPED = glGetIntegerv glGetFloatv glGetVertexAttribiv glGetVertexAttribfv glGetVertexAttribPointerv glGetBufferParameteriv \
    glGetTexParameteriv glGetTexParameterfv glGetTexLevelParameteriv glGetProgramiv glGetShaderiv glGetError glGetUniformLocation \
    glGetAttribLocation glGetString glGetStringi glFinish glFlush glBindBuffer glBindTexture glBindVertexArray glUseProgram glActiveTexture \
    glBufferData glBufferSubData glVertexAttribPointer glEnableVertexAttribArray glDisableVertexAttribArray glDrawArrays glDrawElements \
    glUniform1i glUniform4fv glUniformMatrix4fv glIsEnabled glReadPixels glFenceSync glClientWaitSync

# the bench with the host gl calls of every row listed under it
ios-gl-count:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native -Icore/session \
	    app/native/brighton_egl.c app/native/brighton_stats.c app/native/brighton_ios_gl.c app/native/brighton_ios_gl_transfer.c app/native/brighton_ios_gl_extra.c app/native/brighton_ios_gl_format.c app/native/brighton_pvrtc.c app/native/brighton_ios_gl_fixed.c app/native/brighton_ios_gl_fixed_program.c tests/ios_gl_bench.c tests/ios_gl_count.c \
	    $(addprefix -Wl$(comma)--wrap=,$(BRIGHTON_GL_WRAPPED)) $(BRIGHTON_GPU_LIBS) -o .build/app-tests/ios-gl-count
	EGL_PLATFORM=surfaceless .build/app-tests/ios-gl-count

ios-gl-bench:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native -Icore/session \
	    app/native/brighton_egl.c app/native/brighton_stats.c app/native/brighton_ios_gl.c app/native/brighton_ios_gl_transfer.c app/native/brighton_ios_gl_extra.c app/native/brighton_ios_gl_format.c app/native/brighton_pvrtc.c app/native/brighton_ios_gl_fixed.c app/native/brighton_ios_gl_fixed_program.c tests/ios_gl_bench.c \
	    $(BRIGHTON_GPU_LIBS) -o .build/app-tests/ios-gl-bench
	EGL_PLATFORM=surfaceless .build/app-tests/ios-gl-bench

.PHONY: ios-gl-present-bench
ios-gl-present-bench:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native -Icore/session \
	    app/native/brighton_egl.c app/native/brighton_stats.c app/native/brighton_ios_gl.c app/native/brighton_ios_gl_transfer.c app/native/brighton_ios_gl_extra.c app/native/brighton_ios_gl_format.c app/native/brighton_pvrtc.c app/native/brighton_ios_gl_fixed.c app/native/brighton_ios_gl_fixed_program.c tests/ios_gl_present_bench.c \
	    $(BRIGHTON_GPU_LIBS) -o .build/app-tests/ios-gl-present-bench
	EGL_PLATFORM=surfaceless .build/app-tests/ios-gl-present-bench

.PHONY: ios-gl-capability-test
ios-gl-capability-test:
	@mkdir -p .build/app-tests
	$(BRIGHTON_HOST_CC) -std=c99 -Wall -Wextra -Werror -O2 -Iapp/native -Icore/session \
	    app/native/brighton_egl.c app/native/brighton_stats.c app/native/brighton_ios_gl.c app/native/brighton_ios_gl_transfer.c app/native/brighton_ios_gl_extra.c app/native/brighton_ios_gl_format.c app/native/brighton_pvrtc.c app/native/brighton_ios_gl_fixed.c app/native/brighton_ios_gl_fixed_program.c tests/ios_gl_gpu_test.c tests/ios_gl_capabilities.c \
	    -Wl,--wrap=eglQueryString -Wl,--wrap=glGetString $(BRIGHTON_GPU_LIBS) -o .build/app-tests/ios-gl-capability-test
	EGL_PLATFORM=surfaceless MESA_GLES_VERSION_OVERRIDE=3.0 .build/app-tests/ios-gl-capability-test --copy-attributes
	EGL_PLATFORM=surfaceless MESA_GLES_VERSION_OVERRIDE=3.0 BRIGHTON_TEST_REUSABLE_SYNC=1 .build/app-tests/ios-gl-capability-test --displayed-image-cache
	EGL_PLATFORM=surfaceless BRIGHTON_TEST_GL_HIDE=GL_EXT_copy_image .build/app-tests/ios-gl-capability-test --copy-levels
	EGL_PLATFORM=surfaceless BRIGHTON_TEST_GL_HIDE=GL_KHR_debug .build/app-tests/ios-gl-capability-test --markers
	EGL_PLATFORM=surfaceless BRIGHTON_TEST_GL_HIDE=GL_EXT_separate_shader_objects .build/app-tests/ios-gl-capability-test --pipelines
	EGL_PLATFORM=surfaceless BRIGHTON_TEST_GL_HIDE=GL_EXT_geometry_shader .build/app-tests/ios-gl-capability-test --smoothing
