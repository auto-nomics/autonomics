export type Project = {
  id: string;
  title: string;
  main_file: string;
  article_ids: string[];
  /** Citation keys in the sources that resolve; computed by the server. */
  cited_count?: number;
  created_at: string;
  updated_at: string;
};
export type SourceFile = {
  path: string;
  content: string;
  revision: number;
  updated_at: string;
};
export type Revision = {
  id: string;
  path: string;
  content: string;
  revision: number;
  actor: string;
  message: string;
  created_at: string;
};
/** One commit of the project's git history. */
export type GitCommit = {
  id: string;
  parent: string;
  author: string;
  message: string;
  created_at: string;
  /** Files added, deleted or modified by this commit. */
  changed: number;
};
/** One file's change in a commit. */
export type GitChange = {
  status: "added" | "deleted" | "modified";
  path: string;
  /** Unified diff; empty for binary files. */
  patch: string;
  binary: boolean;
  before: string;
  after: string;
};
export type GitCommitDetail = GitCommit & { changes: GitChange[] };
export type Detail = {
  project: Project;
  /** The snapshot this state was read from; restoring a project hands it back. */
  snapshot?: string;
  /** The project's history is kept as a git repository. */
  git?: boolean;
  cited_count?: number;
  files: SourceFile[];
  assets?: Array<{
    path: string;
    revision: number;
    byte_size: number;
    updated_at: string;
  }>;
};
export const projectPath = (id: string) =>
  `/bib/manuscripts/${encodeURIComponent(id)}`;
