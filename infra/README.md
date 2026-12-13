# Autonomics Infrastructure

This directory holds the local test environment for VFS object-storage
backends.

Current contents:

- `docker/`: a Garage (S3-compatible) object-storage stack with a web UI; see
  `docker/README.md`.

Dataset persistence is handled by the VFS mounts configured in
`$AUTONOMICS_STATE_DIR/vfs.toml`; project documentation describes those mounts.
