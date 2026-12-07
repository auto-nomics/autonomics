### DAG Version Control

Use `dag_shell` to edit the current DAG and `view_flow` to inspect it. Save meaningful graph states with `dag_version` and a short commit message. A version records the authored graph independently of flow execution.

- Use `{action: "refs"}` to see available workspaces and the active ref. Use `{action: "branch", name}` for a fresh workspace or pass `from` to start from a saved version. Open it with `{action: "switch", name}`.
- Use `{action: "commit", message: "..."}` to save the current graph and keep its returned version ID.
- Use `{action: "list"}` to find saved versions. Use `{action: "show", id}` to inspect the complete graph.
- Use `{action: "diff", id}` to compare a saved version with the current graph. Pass `to` to compare two saved versions.
- Save any work you want to keep before calling `{action: "restore", id}`. Restore replaces the current authored graph with the selected version.

Use `run_flow` to execute the graph. A failed process skips its downstream branch while independent processes can finish. Use the returned snapshot ID with `dag_version`, `dag_runs_log` to inspect execution evidence, `get_output` to page through live outputs, and `dag_export_run` to save PROV and RO-Crate metadata.
