# ADR 0007 Worker target admission

Status: Accepted

For backend-supplied targets, including updates, pings, scans, Advanced pings and permission refreshes, require a numeric IPv4 address with a first octet from 1 through 223 and a port from 1 through 65535. This admits loopback, private and other special-purpose IPv4 addresses within that range. The worker honors `[worker].exclude` and `[worker].exclude_file` for supplied targets and random discovery. If configured exclusions fail to load, abort startup. If a reload fails, retain the previous list so opt-outs continue to apply.

Random discovery skips first octets zero and above 223, as well as `10.0.0.0/8`, `127.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `192.0.0.0/24`, `192.0.2.0/24`, `192.88.99.0/24`, `169.254.0.0/16`, `100.64.0.0/10`, `198.18.0.0/15`, `198.51.100.0/24`, and `203.0.113.0/24`.

A probe failure caused by the worker cannot establish that the server is offline. Classify local permission, memory, descriptor, address and routing failures separately using `EPERM`, `ENOMEM`, `EACCES`, `ENFILE`, `EMFILE`, `EADDRNOTAVAIL`, `ENETDOWN`, `ENETUNREACH`, and `ENOBUFS`. Back off on immediate local discovery errors so an immediate retry does not consume the runtime. Check for an available backend session before pausing discovery for an update cycle so disconnected workers can still run discovery.
