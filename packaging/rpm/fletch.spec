%global debug_package %{nil}
%global _lto_cflags %{nil}

Name:           fletch
Version:        0.1.22
Release:        1%{?dist}
Summary:        Fast command palette, app launcher, clipboard hub, and script runner

License:        AGPL-3.0-or-later
URL:            https://github.com/novakr12/fletch
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.zst

ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
BuildRequires:  desktop-file-utils
BuildRequires:  systemd-rpm-macros
BuildRequires:  zstd

Requires:       hicolor-icon-theme
Requires:       libX11
Requires:       libX11-xcb
Requires:       libXcursor
Requires:       libXi
Requires:       libxkbcommon
Requires:       libxkbcommon-x11
Requires:       libwayland-client
Recommends:     wl-clipboard
Recommends:     xdg-utils
Recommends:     curl

%description
Fletch is a lightweight, local-first command palette built in Rust with iced
and tiny-skia. Launch apps, switch windows, search files, evaluate math and
unit conversions, manage clipboard history with images and pinning, and run
autonomous or interactive PTY scripts directly inside the palette.

%prep
%autosetup -n %{name}-%{version}
rm -rf ../cargo-vendor ../cargo-home
tar --zstd -xf %{SOURCE1} -C ..
mkdir -p ../cargo-home
cat > ../cargo-home/config.toml << EOF
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "$(cd ../cargo-vendor && pwd)"
EOF

%build
unset CFLAGS CXXFLAGS LDFLAGS
export CARGO_HOME="$(cd ../cargo-home && pwd)"
export CARGO_NET_OFFLINE=true
cargo build --release --locked --offline

%install
install -Dm755 target/release/fletch \
  %{buildroot}%{_bindir}/fletch
install -Dm644 packaging/linux/io.github.novakr12.Fletch.desktop \
  %{buildroot}%{_datadir}/applications/io.github.novakr12.Fletch.desktop
install -Dm644 packaging/linux/io.github.novakr12.Fletch.metainfo.xml \
  %{buildroot}%{_datadir}/metainfo/io.github.novakr12.Fletch.metainfo.xml
install -Dm644 packaging/linux/fletch.service \
  %{buildroot}%{_userunitdir}/fletch.service
install -Dm644 assets/fletch.svg \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.novakr12.Fletch.svg

%check
desktop-file-validate \
  %{buildroot}%{_datadir}/applications/io.github.novakr12.Fletch.desktop

%files
%license LICENSE
%doc README.md
%{_bindir}/fletch
%{_datadir}/applications/io.github.novakr12.Fletch.desktop
%{_datadir}/metainfo/io.github.novakr12.Fletch.metainfo.xml
%{_userunitdir}/fletch.service
%{_datadir}/icons/hicolor/scalable/apps/io.github.novakr12.Fletch.svg

%changelog
* Sat Jan 02 2027 novakr12 <novakr12@users.noreply.github.com> - 0.1.22-1
- Bug fixes and hardening across clipboard history, script execution, IPC, hotkeys, and packaging

* Mon Dec 28 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.19-1
- Add offline emoji picker, clipboard filter pills, and Ctrl+D Dropline bridge

* Mon Dec 28 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.18-1
- Automatically restart the background daemon after package updates once hidden and idle

* Sun Dec 27 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.17-1
- Scrolling with the mouse wheel is smooth, and long clipboard previews scroll without stutter
- The app follows the light or dark setting of your desktop through the desktop portal, also when you change it while Fletch is running
- The saved file search index can only be read by your own user account

* Sat Dec 26 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.16-1
- File search reuses a persistent index refreshed from file modification times, so lookups are much faster
- On Windows, clipboard changes are detected as they happen instead of checking on a timer, which uses far less CPU

* Sat Dec 26 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.15-1
- Restart, Shut Down and Log Out need a second Enter, so one wrong key no longer ends your session
- Clear Unpinned asks first and shows how many items it will delete
- A search with no match no longer says that your clipboard history or scripts are empty

* Sat Dec 26 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.14-1
- The highlighted item stays highlighted when results reload or something new is copied, so Enter and Delete act on the right one
- Packages now list every window library the app needs, so it also starts on a minimal system

* Fri Dec 25 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.13-1
- Show a notification when a script needs your input while Fletch is hidden

* Thu Dec 24 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.12-1
- Open scripts in your own terminal with the new Terminal window choice

* Thu Dec 24 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.11-1
- Quitting or restarting Fletch no longer closes the apps you opened from it
- Interactive scripts have no time limit unless you set one, and Del asks for a second click
- Changes you make in config.json are kept, and mistakes in it are shown
- Pictures copied in a browser are saved as pictures
- The calculator handles decimal commas, percent chains and big numbers
- Typing the full name of a file opens the file, not a website
- On GNOME, reading the clipboard no longer takes the keyboard focus

* Thu Dec 24 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.10-1
- Arrow keys and Tab work in the launcher while a script runs
- Starting a second script no longer stops the running one
- Esc hides the window with one press
- Ctrl+Delete deletes the selected script, after a second press

* Wed Dec 23 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.9-1
- Add a button that checks for new versions
- Fix a crash when typing words with letters like č or š
- Finish scripts that leave a program running, and keep file permissions when editing

* Wed Dec 23 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.8-1
- Find new files the next time the window opens
- Say so when the file limit is reached

* Wed Dec 23 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.7-1
- Show script output across the whole window, with Expand and Shrink buttons
- Scroll script output with the arrow and Page keys

* Tue Dec 22 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.6-1
- Make the tray icon brighter and easier to see on dark and light bars

* Tue Dec 22 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.5-1
- Use far less CPU in the background by waiting for clipboard changes on Wayland instead of checking every second

* Tue Dec 22 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.4-1
- Keep password-manager entries out of clipboard history, restrict the data folder to the user, and stop script child processes on stop or timeout

* Mon Dec 21 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.3-1
- Smoother per-line script log scrolling, output coalescing, and sticky tail-following with a jump-to-latest button

* Mon Dec 21 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.2-1
- Automatically detect newly installed or removed applications when opening Fletch

* Sun Dec 20 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.1-1
- Stability, performance, memory usage, security improvements, and GUI-editable keybinds across core and UI

* Sun Dec 20 2026 novakr12 <novakr12@users.noreply.github.com> - 0.1.0-1
- Initial release of Fletch
