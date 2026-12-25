# Guardian on Linux: a design note

Nothing here is built. Guardian runs on macOS only. This note says what a Linux version would
measure, so that a server and a Mac mean the same thing by `clear`, `strained` and `critical`.

## What stays

The levels, the hysteresis, the usage report, the S10 exporter and the config file do not depend
on macOS. Only `src/sampler/`, the thermal reading, the crash-report scan and the hooks into the
menu bar app do.

## Where each reading comes from

| Reading | macOS today | Linux |
|---|---|---|
| CPU use | Mach host statistics | `/proc/stat`, or `cpu.stat` in the cgroup |
| Memory available | Mach VM statistics | `MemAvailable` in `/proc/meminfo`, or `memory.max` less `memory.current` |
| Memory pressure | the kernel's own level | PSI: `/proc/pressure/memory`, or `memory.pressure` in the cgroup |
| Swap | `vm.swapusage` | `SwapTotal` and `SwapFree` in `/proc/meminfo` |
| Killed for memory | Jetsam reports | `oom_kill` in the cgroup's `memory.events` |
| Heat | the thermal state | CPU throttle counts in `/sys`; often missing on a virtual machine |

## The redline comes from PSI

PSI (pressure stall information) says what share of time work stood still for want of CPU,
memory or disk. That is the question Guardian asks. High CPU use with no stall is good use. The
proposed first rule, to be checked on real machines before anybody relies on it:

- `critical`: `full avg10` for memory above 10, or a new `oom_kill`.
- `strained`: `some avg10` for memory above 10, or for CPU above 40.
- `clear`: neither.

Some kernels are built without PSI, or start with it off (`psi=1` turns it on). Then Guardian must
say that it cannot judge pressure. It must not report `clear`.

## Containers

Inside a container `/proc/meminfo` shows the host. A container with a 2 GB limit on a 64 GB host
would look nearly empty until the moment it is killed. So read the cgroup first (version 2, at
`/sys/fs/cgroup`), and use the host's files only when no limit is set.

CPU works the same way. Use is `usage_usec` divided by the quota in `cpu.max`, and
`throttled_usec` says how long the container waited for its next share.

## Idle money

On a rented machine, idle time costs money. `guardian usage` already measures it. The S10 export
lets one page show every machine. Guardian should report that a machine is idle, and leave
stopping it to a person or to the platform's own scale-to-zero.

## Order of work

1. Move the readings behind one interface, with the macOS code as the first version of it.
2. Add the Linux readings, tested against saved `/proc` and cgroup files.
3. Run it next to a real workload for two weeks, and set the PSI limits from what it shows.
4. Ship a systemd unit and a container image. Leave the process killer off on servers.
