# pirack

Drives the small displays and buttons on a UCTRONICS Pi Rack Pro (SKU RM0004).

It is one static Rust binary that replaces the vendor's C program. It spawns no
processes, uses about 1 MB of memory, and sends only the pixels that changed.

| | |
|---|---|
| ![Overview](docs/screens/overview.png) | ![System](docs/screens/system.png) |
| ![Network](docs/screens/network.png) | ![Storage](docs/screens/storage.png) |
| ![Alert](docs/screens/alerts.png) | ![Identify](docs/screens/identify.png) |
| ![Restart](docs/screens/restart.png) | ![Shut down](docs/screens/shutdown.png) |

- **Pages** rotate every 8 seconds: overview, system, network, storage.
- **Alerts** interrupt the rotation and turn the header red: under-voltage, high
  temperature, no network, memory or disk nearly full.
- **The button** opens a power menu. The display goes dark for about ten seconds, then
  offers to restart the Pi, and ten seconds later to shut it down. Press again to pick
  the option on screen, or wait to cancel.
- **Identify** flashes a display so you can find that Pi in the rack:
  `systemctl kill -s USR1 pirack`

## Install

You need Ansible on your computer, and a 64-bit Pi OS, DietPi or similar on the Pis.

```bash
ansible-playbook -i 10.0.0.11,10.0.0.12, -u root playbooks/deploy.yml
```

Reboot each Pi when convenient, to switch the I2C bus to 400 kHz. The display works
before that, but redraws are about four times slower.

Settings are in `/etc/pirack.toml`; [deploy/pirack.toml](deploy/pirack.toml) explains
them. Logs are in `journalctl -u pirack -u pirack-update`.

## Updates

Every push to `main` that changes code is tested, built and published as a GitHub
release. Each Pi checks for a new release about every five minutes, verifies its
checksum and restarts the display. If the new version does not stay up, the Pi puts the
previous one back and skips that release.

This means that anyone who can push to `main` can run code as root on the Pis. Protect
the branch accordingly. To stop updates on a Pi: `systemctl disable --now pirack-update.timer`

Only the binary updates itself. After changing anything in `deploy/`, run the playbook
again.

## Develop

```bash
cargo test
cargo run --example preview -- docs/screens   # draw every screen to a PNG

# Build for a Pi and install that build
rustup target add aarch64-unknown-linux-musl
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
  cargo build --release --target aarch64-unknown-linux-musl
ansible-playbook -i 10.0.0.11, -u root playbooks/deploy.yml \
  -e pirack_binary=$PWD/target/aarch64-unknown-linux-musl/release/pirack
```

To add a page, add a variant to `Page` in `src/screens.rs` and a function that draws it.

## Hardware notes

These were measured on RM0004 racks with Pi 4Bs; the vendor does not document them.

- The display is an ST7735 behind a microcontroller at I2C address `0x18`.
- The button goes to that microcontroller, not to the Pi. A press toggles the button's
  LED, pulls GPIO4 low for 0.95 s and restarts the display. During the restart the I2C
  bus is blocked for about ten seconds.
- After some presses, five seconds without display traffic make the microcontroller
  blank the panel and pulse GPIO4 again, although nobody pressed anything. The daemon
  therefore always sends something.
- It also pulses GPIO4 when the display is first used after a boot. That is why the
  power menu needs two presses, and why you should not use the vendor's
  `dtoverlay=gpio-shutdown`: a false pulse would shut the Pi down.
- A press holds the I2C clock (GPIO3) low for a few seconds, which should also wake a Pi
  that has shut down. This has not been tested yet.

[data/NVMe_User_Guide.md](data/NVMe_User_Guide.md) is the vendor's guide to booting a
Pi 5 from NVMe.

## AI usage

See [AI_USAGE.md](AI_USAGE.md).
