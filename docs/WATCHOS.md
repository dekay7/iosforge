# Apple Watch Apps

A project has a Watch app when `iosforge.toml` names its scheme. `iosforge adopt` fills this in for new projects:

```toml
[watchos]
scheme = "MyWatch"                 # builds the Watch app alone
app_name = "MyWatch"               # default: the scheme
device_name = "myapp-watch"        # default: the simulated iPhone's name with -watch
device_model = "Apple Watch Series 11 (46mm)"
runtime = "24S118"                 # watchOS 27.2
test_command = "python3 scripts/watch_test.py {phone} {watch} {out}"
```

(`[watch]` is something else: the background commit watcher.)

## Set up

```bash
iosforge setup --watchos --xcode ~/Downloads/Xcode_27.xip
iosforge sim setup
iosforge doctor
```

xtool, which builds iPhone apps, has no watchOS SDK. x86Sim's app tools do, so every build of a project with a Watch app uses those. They live in `~/.local/share/iosforge/watchos`, apart from the iPhone tools. On Debian and Ubuntu, setup needs `pkg-config`, a C compiler and Python 3, and no root. On other systems it lists the packages to install.

## Build and test

```bash
iosforge build                        # iPhone app with the Watch app inside
iosforge build --target watch-device  # Watch app alone, for real Watches, unsigned
iosforge sim test                     # the iPhone app's XCTests, as before
iosforge sim test-watch               # both apps on a paired iPhone and Watch
iosforge sim --watch start            # boot both and use them in `iosforge sim hub`
iosforge sim --watch ui snapshot
```

`sim test-watch` fails when either app quits. `test_command` adds your own checks. It runs after both apps opened, can call `x86sim --phone <device> ...`, and gets `{phone}`, `{watch}`, `{app}`, `{watch_app}` and `{out}`. The commit watcher runs it too. XCTest bundles for the Watch app itself are not run yet.

Things to know when writing a test: the Watch goes back to its clock when idle, so launch the app again before looking at it. Removing the iPhone app removes the Watch app too.

## Release

The Watch app ships inside the iPhone app, so `iosforge deploy --main` and `iosforge deploy --local` release both. `iosforge build` and the workflow from `iosforge adopt --with-workflows` check that the Watch app is inside and that its versions match, because App Store Connect refuses it otherwise.
