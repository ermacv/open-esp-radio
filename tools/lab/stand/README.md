# oer-tools-lab-stand

`cargo stand`'s one executable (`.cargo/config.toml`). It runs the LAB service
when its first argument is `serve`, as the service's systemd user unit starts
it, and the client commands (`oer-tools-lab-cli`) otherwise.

The package exists for the dependency rule: the client library reaches the
stand only through the service's protocol and never builds against the service
(`tools/test/layers/tests/lab_service_boundary.rs`). One executable must still
hold both, so that the service a tree runs is the tree's own build. This
package is that meeting point, and the rule's one named exception.
