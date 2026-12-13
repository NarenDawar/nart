import { useState } from "react";
import { commands, type ProjectId, type SourceRef } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

function distinct(sources: SourceRef[]): SourceRef[] {
  const seen = new Set<string>();
  const out: SourceRef[] = [];
  for (const s of sources) {
    if (seen.has(s.relPath)) continue;
    seen.add(s.relPath);
    out.push(s);
  }
  return out;
}

function baseName(relPath: string): string {
  const i = relPath.lastIndexOf("/");
  return i === -1 ? relPath : relPath.slice(i + 1);
}

function folderPart(relPath: string): string | null {
  const i = relPath.lastIndexOf("/");
  return i === -1 ? null : relPath.slice(0, i);
}

/**
 * The folder excerpts a reply used, one entry per file. A click shows the
 * file in its folder; nothing is opened.
 */
export function Sources({
  sources,
  projectId,
}: {
  sources: SourceRef[];
  projectId: ProjectId | null;
}) {
  const [problem, setProblem] = useState<string | null>(null);
  const files = distinct(sources);

  if (files.length === 0) return null;

  const openFile = (relPath: string) => {
    if (projectId === null) return;
    setProblem(null);
    commands.openProjectFile(projectId, relPath).catch((e: unknown) => {
      setProblem(errorText(e));
    });
  };

  return (
    <div className="sources">
      <p className="sources__label">From your folder:</p>
      <ul className="sources__list">
        {files.map((s) => {
          const name = baseName(s.relPath);
          const folder = folderPart(s.relPath);
          return (
            <li key={s.relPath}>
              {projectId === null ? (
                <>
                  <span className="sources__file">{name}</span>
                  {folder !== null && <span className="sources__path">{folder}</span>}
                </>
              ) : (
                <button
                  type="button"
                  className="sources__file"
                  title={`Show ${s.relPath} in its folder`}
                  onClick={() => {
                    openFile(s.relPath);
                  }}
                >
                  {name}
                  {folder !== null && <span className="sources__path">{folder}</span>}
                </button>
              )}
            </li>
          );
        })}
      </ul>
      {problem !== null && (
        <p className="sources__problem" role="alert">
          {problem}
        </p>
      )}
    </div>
  );
}
