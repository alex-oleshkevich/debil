# Mobile development in debil: research

Written 27 December 2026. Nothing here was tried on a device: this machine has no `/dev/kvm`. "SDK 37.3.10" means a file of the installed
Android emulator, read directly. **[I]** marks my own inference. **[?]** marks what I could not confirm.

## Recommendation

1. **Use two sources of pictures, as Android Studio does.** The emulator gives raw pixels over its own gRPC service, with no video codec; a real phone goes through `scrcpy-server`.
2. **Build the emulator first.** It needs no decoder, no patent licence and nothing installed on the device, and a scaled frame fits the image path of our browser tab.
3. **For phones, pin one version of scrcpy-server** and try VP8 first, H.264 through a decoder the system already has second, and OpenH264 last.
4. **Write the tools of the agent in Rust and copy the ideas of `agent-device`** (named elements, refs, "act, then show what changed"). Do not depend on it, but its MIT helper APK is worth reusing.
5. **Leave iOS, audio, camera and foldables out of the first version**, and ask before touching a real phone.

**What was wrong in our draft**

- *scrcpy for everything.* On an emulator it encodes video in software inside the guest, only for us to decode it again. Expo's code says that encoder [holds 60 fps only below about one megapixel](https://unpkg.com/expo-device-hub@0.26.1/vendor/serve-emu/dist/scrcpy.js).
- *Cisco's OpenH264 binary solves patents.* Its licence covers [personal use, or uses without remuneration](https://www.openh264.org/BINARY_LICENSE.txt), and has four more conditions. Our users mostly work for money **[I]**.
- *H.264 is the only choice.* scrcpy has had [VP8 and VP9 since 4.1](https://github.com/Genymobile/scrcpy/releases/tag/v4.1).
- *The UI list is easy.* Plain `uiautomator dump` has a fixed wait for an idle screen, and Compose can leave its cache stale (section 6).
- *Still right:* adb for logs and installs, screenshots plus the element list, `screencap` as the fallback.

## Ways to get the picture

| Way | Speed | Input | Emulator / phone | Licence | Effort **[I]** | Main risk |
| --- | --- | --- | --- | --- | --- | --- |
| **Emulator gRPC, raw RGB** | A frame per change; no official fps figure | Touch (10 fingers), keys, wheel, clipboard | yes / no | Proto Apache-2.0 | Small | Called experimental; next-generation emulator is changing |
| Emulator gRPC, shared memory | Less copying | same | yes / no | same | Small, later | Torn frames; crashed on Apple Silicon before 37.2.12 |
| Emulator WebRTC | Not published | same | yes / no | same | Large | "Experimental, might change without notice" |
| **scrcpy-server** | Claims 30–120 fps, 35–70 ms | Touch, keys, text, clipboard, HID | slow / yes | Apache-2.0 | Medium | Protocol changes with each version; needs a decoder |
| Studio's screen sharing agent | Up to 60 fps | 36 message types | yes / yes, Android 8+ | Apache-2.0 | Large: build it ourselves | Private protocol, no releases for others |
| `adb exec-out screencap` | No official rate **[?]**; for stills | through `adb shell input` | yes / yes | Android | Tiny | Not a live picture |
| Android Device Hub (Google) | Not published | full | yes / yes | Terms not found **[?]** | Tiny | A separate window, not our tab |
| Embed the emulator window | Native | native | yes / no | – | Large | No general way on Wayland; the Qt window is being removed **[I]** |
| `expo-device-hub` | 60 fps target | full | yes / yes | MIT + Apache-2.0 | Medium | Node; ffmpeg with libx264 for emulators |

## 1. How Android Studio does it

**Emulator.** Studio starts it with [`-qt-hide-window -grpc-use-token -idle-grpc-timeout 300`](https://developer.android.com/studio/run/emulator-commandline).
It asks [`streamScreenshot` for RGB888](https://android.googlesource.com/platform/tools/adt/idea/+/refs/heads/mirror-goog-studio-main/streaming/src/com/android/tools/idea/streaming/emulator/EmulatorView.kt), scaled to the size of the view.
I found no use of shared memory in that file or in its controller, so the usual belief that Studio uses it looks wrong today.

**Phone.** Studio pushes [its own agent](https://android.googlesource.com/platform/tools/adt/idea/+/refs/heads/mirror-goog-studio-main/streaming/screen-sharing-agent/GEMINI.md) to `/data/local/tmp` and starts it with `app_process`, the same idea as scrcpy.
Its host code says bundled FFmpeg decoders for H.264 and HEVC ["cannot be used due to licensing restrictions"](https://android.googlesource.com/platform/tools/adt/idea/+/refs/heads/mirror-goog-studio-main/streaming/src/com/android/tools/idea/streaming/device/VideoDecoder.kt).
It uses [VideoToolbox, Media Foundation, or the system's FFmpeg/GStreamer](https://android.googlesource.com/platform/tools/adt/idea/+/refs/heads/mirror-goog-studio-main/streaming/src/com/android/tools/idea/streaming/device/OsVideoDecoder.kt), and bundles VP8, VP9 and AV1. This is the best guide for us.

**Can others use the gRPC service? Yes, with care.**

- *Switching on:* `-grpc <port>`; it is [off by default and "experimental", for the same machine only](https://developer.android.com/studio/releases/emulator). Expo turns it on in a running emulator with [`adb emu grpc <port>`](https://unpkg.com/expo-device-hub@0.26.1/vendor/serve-emu/dist/emulator-grpc.js).
- *Token:* with `-grpc-use-token` each call needs `authorization: Bearer <token>`. The token is `grpc.token` in `$XDG_RUNTIME_DIR/avd/running/pid_<pid>.ini`. The help text calls the file `pid_<pid>_info.ini`, which is wrong (both seen in SDK 37.3.10).
- *JWT:* with `-grpc-use-jwt` we put our public key into the folder named by `grpc.jwks`. [`emulator_access.json`](https://android.googlesource.com/platform/prebuilts/android-emulator/+/refs/heads/main/linux-x86_64/lib/emulator_access.json) says what each issuer may call. Do not pretend to be `android-studio`; the plain token is enough.
- *Without either flag* the port has no protection: the help text says JWT must be turned on explicitly.
- *Licence:* the [proto](https://android.googlesource.com/platform/external/qemu/+/refs/heads/emu-master-dev/android/android-grpc/services/emulator-controller/proto/emulator_controller.proto) is Apache-2.0, so we may copy it.
- *Picture:* PNG, RGBA8888 or RGB888, scaled on request; a new frame only when something changes; `seq` shows lost frames. PNG is called CPU-intensive.
- *Shared memory:* the client owns the file and the proto warns of tearing. macOS had [a crash, fixed in 37.2.12](https://developer.android.com/studio/releases/emulator).
- *Input:* `streamInputEvent` carries touches, keys and wheel. Ten finger slots are shared by all callers. Touch points use the unrotated screen, so we must rotate them; pictures arrive already turned.
- *Clipboard:* get, set and stream. *Speed:* no official number **[?]**. 540×1200 RGB at 60 fps is about 117 MB/s, 1080×2400 about 467 MB/s, so always ask for the size on screen **[I]**.

**What is changing.** A [next-generation emulator](https://developer.android.com/studio/releases/emulator) is in preview for API 37 and later. The Qt window goes away in favour of Android Device Hub. The installed proto already points to newer `v2` services. A small adapter around the proto is enough protection **[I]**.

## 2. scrcpy

- **Licence:** [Apache-2.0](https://github.com/Genymobile/scrcpy/blob/master/LICENSE). We may ship the server with its licence text. The docs say it [can be used with any client that speaks its protocol](https://github.com/Genymobile/scrcpy/blob/master/doc/develop.md).
- **Stability:** none. The protocol is ["internal: it may (and will) change at any time"](https://github.com/Genymobile/scrcpy/blob/master/doc/develop.md), and versions must match exactly. Pin a version and a checksum. The newest is [5.2, 22 December 2026](https://github.com/Genymobile/scrcpy/releases/tag/v5.2).
- **Android:** [5.0+; audio from 11, camera from 12](https://github.com/Genymobile/scrcpy#readme).
- **Latency:** the README claims 35–70 ms. That comes from [a measurement](https://github.com/Genymobile/scrcpy/pull/646) its author now calls very old, and newer devices do better.
- **Low delay needs the frame header.** Without it a parser waits for the next frame, which costs one frame ([same source](https://github.com/Genymobile/scrcpy/pull/646)).
- **Control:** [23 messages](https://github.com/Genymobile/scrcpy/blob/master/server/src/main/java/com/genymobile/scrcpy/control/ControlMessage.java): key, text, touch, scroll, clipboard, rotate, HID devices, start app, resize display, camera and more. Injected text is [ASCII and some accents only](https://github.com/Genymobile/scrcpy/blob/master/FAQ.md); paste or HID covers the rest.
- **Other displays:** an app can run on a [virtual display](https://github.com/Genymobile/scrcpy/blob/master/doc/virtual-display.md) away from the person's screen. Good for agents later, but [Android 17 emulators have an open bug](https://github.com/Genymobile/scrcpy/issues/7125).
- **Secure windows** are black: from Android 12 the shell [may not create secure displays](https://github.com/Genymobile/scrcpy/blob/master/server/src/main/java/com/genymobile/scrcpy/video/ScreenCapture.java). That is right for banking apps; say so in the tab and do not work around it.
- **Phones differ:** Xiaomi needs an [extra switch for input](https://github.com/Genymobile/scrcpy#readme), and some encoders [must be changed by hand](https://github.com/Genymobile/scrcpy/blob/master/doc/video.md).

## 3. Decoding and drawing

| Decoder | State | Licence and catch |
| --- | --- | --- |
| VP8/VP9, libvpx | Mature C library | [BSD](https://chromium.googlesource.com/webm/libvpx/+/refs/heads/main/LICENSE). Android [requires a VP8 encoder on handhelds](https://source.android.com/docs/compatibility/16/android-16-cdd), but only recommends hardware, so speed varies |
| System FFmpeg, loaded at run time | What Studio does on Linux | [LGPL 2.1+](https://www.ffmpeg.org/legal.html), GPL with some parts. Bindings: [`ffmpeg-next`](https://crates.io/crates/ffmpeg-next) 9.1, linked at build time |
| VA-API | [`cros-codecs`](https://crates.io/crates/cros-codecs) 0.0.6, last release June 2025 | BSD-3; depends on drivers |
| VideoToolbox (macOS) | [`objc2-video-toolbox`](https://crates.io/crates/objc2-video-toolbox) | Permissive; part of the system |
| Media Foundation (Windows) | Through the `windows` crate **[?]** not studied | Part of the system |
| OpenH264 | [`openh264`](https://crates.io/crates/openh264) 0.9.10; a 1080p frame takes [2.8–5.7 ms on a fast desktop](https://github.com/ralfbiedert/openh264-rs#performance) | BSD code. If we compile it, [patent fees are ours](https://www.openh264.org/faq.html) |
| Pure Rust | [`rusty_h264`](https://crates.io/crates/rusty_h264) 1.0.0 (23 December), [`rust_h264`](https://crates.io/crates/rust_h264) | Permissive but young; Rust does not remove patents |

**Cisco's binary:** the user's machine must download it separately, the user must be able to switch it off, we must show the text "OpenH264 Video Codec provided by Cisco Systems, Inc.", and repeat the licence.
Its README lists only [Constrained Baseline](https://github.com/cisco/openh264#decoder-features) for decoding; phones may send other profiles **[?]**.
Via LA's briefing says [no royalty up to 100,000 units a year](https://via-la.com/wp-content/uploads/2025/09/avcweb.pdf), but its term ended in 2025. A lawyer should read this before we bundle any H.264 decoder.

**Drawing in GPUI 0.3 (our version).**

- [`surface()`](https://docs.rs/crate/gpui/0.3.0/source/src/elements/surface.rs) takes a `CVPixelBuffer` and exists on macOS and iOS only.
- On Linux the [wgpu renderer ignores surfaces](https://docs.rs/crate/gpui_renderer_wgpu/0.3.0/source/src/wgpu_renderer.rs), and the Windows one draws nothing either. Two proposals for GPU textures were closed without merging ([52669](https://github.com/zed-industries/zed/pull/52669), [60573](https://github.com/zed-industries/zed/pull/60573)).
- So use `RenderImage`, as `crates/app/src/browser_view.rs` does: decode in the background, keep only the newest waiting frame, `drop_image` the old one.
- Images over 512 px get [a texture of their own](https://docs.rs/crate/gpui_renderer_wgpu/0.3.0/source/src/wgpu_atlas.rs), so each frame makes and drops one. At the size of a tab this should be fine **[I]**; it must be measured.

## 4. Alternatives

| Project | Licence | For us |
| --- | --- | --- |
| [Android CLI](https://developer.android.com/tools/agents/android-cli) (Google) | Terms not found **[?]** | It exists and is active: `android run`, `layout`, `input`, `screen capture --annotate`, `emulator start --headless`. Agents can already call it in our terminal. Not a base: it sends [usage data unless `--no-metrics`](https://developer.android.com/tools/agents/android-cli) |
| [Android Device Hub](https://developer.android.com/tools/agents/android-cli/commands/device_hub) | same | Google's window for phones and emulators. Offer "open in Device Hub" at most |
| Google MCP for devices | – | I found the CLI, plugins and [skills](https://github.com/android/skills) (Apache-2.0), not a separate device MCP server **[?]** |
| [Maestro](https://github.com/mobile-dev-inc/Maestro) | Apache-2.0 | Has an MCP server, needs Java 17. For users' tests, not our core |
| [Appium UiAutomator2](https://github.com/appium/appium-uiautomator2-driver) | Apache-2.0 | Heavy, needs Node. Teaches selectors |
| [Mobile MCP](https://github.com/mobile-next/mobile-mcp) | Apache-2.0 | Good list of tools. Its engine [`mobilecli` is under FSL](https://github.com/mobile-next/mobilecli/blob/main/LICENSE), which forbids competing use: do not bundle |
| [`android-emulator`](https://crates.io/crates/android-emulator) | MIT or Apache-2.0 | Rust client for the emulator's gRPC. Very young; read it as an example, keep our own small client |
| [Emulator containers](https://github.com/google/android-emulator-container-scripts) | Apache-2.0 | Needs KVM. Shows WebRTC; useful for CI |
| [Waydroid](https://github.com/waydroid/waydroid) | GPL-3.0 | Container, so no KVM **[I]**. If adb sees it, it works like a phone; do not bundle |
| [redroid](https://github.com/remote-android/redroid-doc) | Apache-2.0, kernel modules GPL-2.0 | Privileged container and binder. A remote device at most |
| [Genymotion](https://docs.genymotion.com/desktop/Get_started/Requirements/) | Commercial | Seen through adb. The free edition is for personal use |

## 5. iOS

- **iPhone from Linux:** possible, with limits.
  - [go-ios](https://github.com/danielpaulus/go-ios) (MIT) installs, reads logs, takes screenshots or MJPEG, runs WebDriverAgent and signs with a P12 file. iOS 17+ needs a tunnel started with `sudo`.
  - [pymobiledevice3](https://doronz88.github.io/pymobiledevice3/latest/guides/screen-mirroring/) shows and controls the live screen on Linux, from **iOS 27** only. It is GPL-3.0: call it as a separate program, never link it.
  - [libimobiledevice](https://github.com/libimobiledevice/libimobiledevice) is LGPL-2.1.
  - [WebDriverAgent](https://github.com/appium/WebDriverAgent) (BSD) must be signed. With a free account a profile [expires after 7 days](https://developer.apple.com/support/compare-memberships/). Building an iOS app needs Xcode, so a Mac.
- **Simulator:** macOS only. [`serve-sim`](https://github.com/EvanBacon/serve-sim) (Apache-2.0) reads the framebuffer at 60 fps, but needs Node, Apple Silicon and private interfaces. [`idb`](https://github.com/facebook/idb) (MIT) has a companion on the Mac and a client anywhere.
- **[ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit)** captures windows from macOS 12.3. It needs a visible window and a permission, so it is second best **[I]**.
- **A Mac over SSH** would give the full simulator on Linux: build with `xcodebuild`, control with `simctl`, and forward a video stream. T3 Code [does this](https://github.com/pingdotgg/t3code/blob/ec38add5e095629dc9991ee20edecee839546c38/docs/user/devices.md). It fits our remote servers and is the best later step.

## 6. How the agent should see the device

- **Element list first, screenshot when needed.** In [AndroidWorld, table 3](https://arxiv.org/html/2405.14573v2), GPT-4 Turbo solved 30.6% with the list alone and 25.4% with list and picture; Gemini 1.5 Pro 19.4% and 22.8%. The models are old and the runs vary, so read this only as "neither wins always".
- **Speed:** with a helper that stays running, agent-device measured (median, emulator) [28 ms to look, 53 ms to tap, 69 ms for a screenshot](https://github.com/callstack/agent-device/blob/89acd6e1e78985d0b39aa8b499a4f2783ff6fc94/docs/evidence/android-automation-performance-2026-10-19.md). These are its own numbers.
- **Trouble with the plain list:** [their notes](https://github.com/callstack/agent-device/blob/89acd6e1e78985d0b39aa8b499a4f2783ff6fc94/android/snapshot-helper/README.md) say `uiautomator dump` has a fixed idle wait, and that Compose sends no events to it, so an old tree can come back unless the cache is dropped.
- **Names:** Compose needs [`testTagsAsResourceId`](https://developer.android.com/develop/ui/compose/testing/interoperability). Flutter's `Semantics(identifier:)` [becomes the resource-id](https://api.flutter.dev/flutter/semantics/SemanticsProperties/identifier.html). React Native has [`testID`](https://reactnative.dev/docs/view#testid). Whether Flutter builds its tree for our reader without an extra switch is not confirmed **[?]**.
- **Flutter inside:** Google's [Dart MCP server](https://github.com/dart-lang/ai/tree/main/pkgs/dart_mcp_server) (experimental) gives the widget tree, runtime errors and hot reload. Offer it; do not rebuild it.
- **React Native inside:** Metro lists apps at [`/json/list` and speaks the Chrome DevTools protocol](https://github.com/facebook/react-native/blob/main/packages/dev-middleware/README.md). Our debugger may be able to attach **[I]**.

## 7. Logs, crashes, build and run

- **Logs:** `adb logcat -v threadtime,epoch,uid`. Filter in our window by [`--uid`](https://android.googlesource.com/platform/system/logging/+/refs/heads/main/logcat/logcat.cpp), not by pid: a pid changes at each start **[I]**. Copy Studio's words [`package:mine`, `level:`, `is:crash`, `is:stacktrace`](https://developer.android.com/studio/debug/logcat).
- **Crashes:** the [`crash` buffer](https://developer.android.com/tools/logcat). For ANRs, [trace files or `adb bugreport`](https://developer.android.com/topic/performance/vitals/anr); without root the bug report is the safe way.

| Kind | Start | Reload |
| --- | --- | --- |
| Gradle | [`./gradlew installDebug`](https://developer.android.com/build/building-cmdline), then `adb shell am start`; or `android run` | Start again |
| Flutter | [`flutter run --machine -d <id>`](https://github.com/flutter/flutter/blob/master/packages/flutter_tools/doc/daemon.md): JSON on stdin and stdout | `app.restart`; [debug mode only](https://docs.flutter.dev/tools/hot-reload) |
| React Native | [`npx react-native run-android --deviceId <id>`](https://github.com/react-native-community/cli/blob/main/packages/cli-platform-android/README.md) | Metro, by itself |
| Expo | [`npx expo run:android --device <name>`, `npx expo start`](https://docs.expo.dev/more/expo-cli/) | Metro; `r` reloads |

Run these in our terminal, so output, questions and the sandbox stay the same.

## 8. Risks

- **The agent has a second way in.** With shell access it can call `adb`, or read the emulator token, past any question our tools ask **[I]**. `adb` must go through the command rules, and the token folder and adb port stay outside the sandbox.
- **adb is powerful, and shared.** Google warns that mirroring [passes over an unencrypted channel that other users of the machine can intercept](https://developer.android.com/studio/run/device). Bind to 127.0.0.1 only, and never run `adb tcpip` for the user.
- **Text on the screen can give orders.** Research shows [agents failing against fake notifications and overlays](https://arxiv.org/abs/2510.20333) and [content planted inside apps](https://arxiv.org/abs/2507.04227). Mark screen text as untrusted, as for web pages, and ask before sending, buying, deleting or changing settings.
- **A personal phone holds a private life.** Emulators are the default. A phone needs a clear yes, once per device; the agent sees only the app under development unless allowed more; pictures and logs are not kept.
- **Licences.** The SDK terms [forbid redistribution (3.4), except open-source parts under their own licence (3.5)](https://developer.android.com/studio/terms). Find the user's SDK; do not ship it. Keep GPL (Waydroid, pymobiledevice3) and FSL (`mobilecli`) out of the package. I found no AGPL in what we need.
- **KVM.** The emulator's own help (SDK 37.3.10) says that `-accel off` is refused unless a special variable is set, so on Linux KVM is needed in practice; [check with `emulator -accel-check`](https://developer.android.com/studio/run/emulator-acceleration). Say plainly what is missing and offer a phone.

## 9. How T3 Code does it, and `agent-device`

T3 Code's device tools are in the public repository (MIT). T3 joins two separate Node programs, [installed with npm at fixed versions](https://github.com/pingdotgg/t3code/blob/ec38add5e095629dc9991ee20edecee839546c38/apps/server/src/device/DeviceToolchain.ts): `expo-device-hub` 0.26.1 for the person, `agent-device` 0.22.0 for the agent.

- **Picture:** for emulators the hub's default is [gRPC, RGB888](https://unpkg.com/expo-device-hub@0.26.1/dist/server/cli.mjs), the same source I recommend. As T3's panel is a web page, ffmpeg must then [encode H.264 with libx264](https://github.com/pingdotgg/t3code/blob/ec38add5e095629dc9991ee20edecee839546c38/docs/user/devices.md) for WebCodecs. **debil is native and skips that step.** Phones use scrcpy-server 4.0, downloaded from GitHub. iOS uses `serve-sim`.
- **One session?** Not really: one *device*. The person's touches go through the hub, the agent's through [an agent-device session bound to thread and device](https://github.com/pingdotgg/t3code/blob/ec38add5e095629dc9991ee20edecee839546c38/apps/server/src/device/AgentDeviceTarget.ts). They meet on the screen. I found no lock between the two in T3's device code, so both can touch at once.
- **Tools:** only [list, open, screenshot, close](https://github.com/pingdotgg/t3code/blob/ec38add5e095629dc9991ee20edecee839546c38/apps/server/src/mcp/toolkits/device/tools.ts). `device_open` returns a command bound to that device, and [a text telling the agent to use it instead of adb](https://github.com/pingdotgg/t3code/blob/ec38add5e095629dc9991ee20edecee839546c38/apps/server/src/mcp/toolkits/device/handlers.ts). That is advice, not a barrier.
- **Naming and pressing:** `snapshot -i` prints `@e2 [button] "Add"`; the agent runs `press @e2 --settle` and [gets back only what changed](https://github.com/callstack/agent-device#readme). Refs hold for the latest output only. [Selectors](https://github.com/callstack/agent-device/blob/89acd6e1e78985d0b39aa8b499a4f2783ff6fc94/website/docs/docs/selectors.md) such as `role=button label="Continue"` also work.
- **On the device:** a [snapshot helper APK](https://github.com/callstack/agent-device/blob/89acd6e1e78985d0b39aa8b499a4f2783ff6fc94/android/snapshot-helper/README.md) (Android 6+) that reads the tree and injects gestures, started with `am instrument`; and a test keyboard for non-ASCII text, [on by default on emulators only](https://github.com/callstack/agent-device/blob/89acd6e1e78985d0b39aa8b499a4f2783ff6fc94/website/docs/docs/known-limitations.md).
- **Licence, Node, Linux:** MIT; [Node 22.12+](https://github.com/callstack/agent-device/blob/89acd6e1e78985d0b39aa8b499a4f2783ff6fc94/website/docs/docs/installation.md) and a background service. Android works from Linux; local iOS needs a Mac.

| Choice for debil | For | Against **[I]** |
| --- | --- | --- |
| Call agent-device | Much works today, iOS included | Node (we avoid it so far), a second service, changes almost daily, input past our questions and rules |
| **Own tools, copied ideas, their helper APK** | One queue for person and agent, one set of questions, no Node | We maintain it; iOS comes later |
| All our own, no helper | Nothing to install | Slow or stale lists |

**Verdict:** the middle row. Pin the helper APK by checksum with its MIT text, start it over adb, and keep `uiautomator dump` as the fallback when installing is refused. Users who like agent-device can still run it in the terminal.

## First version

**In**

1. Find the SDK, adb, emulators and phones; say what is missing (KVM, licences, a virtual device).
2. Start an emulator with `-no-window -grpc-use-token`, or attach to a running one. Live picture, mouse, keyboard, wheel, Back, Home, Recents, rotate, clipboard.
3. Logs beside it: filter by app, level and text; crashes marked; "send to chat".
4. Run buttons for Gradle, Flutter, React Native and Expo, in our terminal.
5. Agent tools: list, open, look (elements, picture on request), press, type, swipe, key, wait for, logs, install and start. After each action return what changed.
6. One queue for input: when the person touches the screen, the agent waits.
7. Phones without a live stream: stills through `screencap`, input through adb, after consent.

**Second:** live phones through scrcpy-server, pinch, dark mode, font size and language, picking an element into the message.

**Out for now:** iOS, a Mac over SSH, audio, camera, foldables, watches, WebRTC, shared memory, profilers, a layout editor, bundling any SDK part.

## Only an experiment can answer (KVM needed for 1–6)

1. Frame rate, delay and CPU of RGB888 at 540×1200 and 1080×2400, from guest change to our window. Try with and without a GPU.
2. Does `RenderImage` hold 60 fps on Linux without growing memory? If not, is a patch to the renderer worth it?
3. Row order: a comment in the proto says "bottom up". Is the picture upside down?
4. Does the same proto work on the next-generation emulator (API 37), and with `-no-window`?
5. Element list on Compose, Flutter and React Native: helper against `uiautomator dump`, both speed and freshness.
6. Does the helper disturb Maestro, Appium or TalkBack running at the same time?
7. On three real phones: is VP8 fast enough, and which H.264 profiles arrive?
8. Does the agent find a way around our questions through plain `adb` in the sandbox?
