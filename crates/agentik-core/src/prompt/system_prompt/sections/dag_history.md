### DAG Version Control

Use `dag_shell` to edit the current DAG and `view_flow` to inspect it. Save meaningful graph states with `dag_version` and a short commit message. A version records the authored graph independently of flow execution.

- Use `{action: "commit", message: "..."}` to save the current graph and keep its returned version ID.
- Use `{action: "list"}` to find saved versions. Use `{action: "show", id}` to inspect the complete graph.
- Use `{action: "diff", id}` to compare a saved version with the current graph. Pass `to` to compare two saved versions.
- Save any work you want to keep before calling `{action: "restore", id}`. Restore replaces the current authored graph with the selected version.

Use `run_flow` to execute the graph and `dag_runs_log` to inspect execution records and artifacts.
