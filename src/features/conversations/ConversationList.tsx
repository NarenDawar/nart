import * as AlertDialog from "@radix-ui/react-alert-dialog";
import * as ContextMenu from "@radix-ui/react-context-menu";
import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import {
  commands,
  type ConversationId,
  type ConversationSummary,
  type ExportFormat,
  type Project,
  type ProjectId,
} from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";
import { groupByDate } from "./groupByDate";
import "./conversations.css";

const SEARCH_DELAY_MS = 180;

const FORMATS: Record<ExportFormat, { label: string; ext: string }> = {
  markdown: { label: "Markdown", ext: "md" },
  json: { label: "JSON", ext: "json" },
};

/**
 * Asks where to save, then writes the page there. Resolves to the file name
 * saved, or null when the picker was closed. Rejects with the plain reason.
 */
async function exportPage(item: ConversationSummary, format: ExportFormat): Promise<string | null> {
  const { label, ext } = FORMATS[format];
  const base = item.title
    .replace(/[^\p{L}\p{N} _.-]+/gu, " ")
    .replace(/\s+/g, " ")
    .trim();
  const path = await save({
    title: "Export this page",
    defaultPath: `${base === "" ? "page" : base.slice(0, 60)}.${ext}`,
    filters: [{ name: label, extensions: [ext] }],
  });
  if (path === null) return null;
  await commands.exportConversation(item.id, format, path);
  return path.split(/[/\\]/).pop() ?? path;
}

/** The page list and the actions on it. */
export function useConversations() {
  const [items, setItems] = useState<ConversationSummary[]>([]);
  const [search, setSearch] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const query = useRef("");
  const seq = useRef(0);

  const refresh = useCallback(async () => {
    const n = ++seq.current;
    try {
      const q = query.current.trim();
      const list = await commands.listConversations(q === "" ? null : q);
      if (n !== seq.current) return;
      setItems(list);
      setError(null);
    } catch (e) {
      if (n === seq.current) setError(errorText(e));
    } finally {
      if (n === seq.current) setLoading(false);
    }
  }, []);

  // Search as the user types, a moment after they pause.
  useEffect(() => {
    query.current = search;
    const t = setTimeout(() => void refresh(), search === "" ? 0 : SEARCH_DELAY_MS);
    return () => {
      clearTimeout(t);
    };
  }, [search, refresh]);

  const rename = useCallback(
    async (id: ConversationId, title: string) => {
      await commands.renameConversation(id, title);
      await refresh();
    },
    [refresh],
  );

  const remove = useCallback(
    async (id: ConversationId) => {
      await commands.deleteConversation(id);
      await refresh();
    },
    [refresh],
  );

  return { items, search, setSearch, loading, error, refresh, rename, remove };
}

interface ConversationListProps {
  items: ConversationSummary[];
  projects: Project[];
  loading: boolean;
  error: string | null;
  search: string;
  onSearch: (q: string) => void;
  selectedId: ConversationId | null;
  selectedProjectId: ProjectId | null;
  onSelect: (id: ConversationId) => void;
  onOpenProject: (id: ProjectId) => void;
  onPrint: (id: ConversationId) => void;
  onRename: (id: ConversationId, title: string) => Promise<void>;
  onCreateProject: (name: string) => Promise<Project>;
  onMove: (id: ConversationId, projectId: ProjectId | null) => Promise<void>;
  /** Rejects with the plain reason when the page cannot be deleted now. */
  onDelete: (id: ConversationId) => Promise<void>;
  now?: Date;
}

function RenameField({ title, onDone }: { title: string; onDone: (title: string | null) => void }) {
  const [value, setValue] = useState(title);
  const box = useRef<HTMLInputElement>(null);
  const finished = useRef(false);

  useEffect(() => {
    box.current?.select();
  }, []);

  const finish = (save: boolean) => {
    if (finished.current) return;
    finished.current = true;
    onDone(save ? value : null);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      finish(true);
    } else if (e.key === "Escape") {
      e.preventDefault();
      finish(false);
    }
  };

  return (
    <input
      ref={box}
      className="page-item__rename"
      aria-label="Page name"
      value={value}
      maxLength={120}
      autoFocus
      onChange={(e) => {
        setValue(e.target.value);
      }}
      onKeyDown={onKeyDown}
      onBlur={() => {
        finish(true);
      }}
    />
  );
}

function NewProjectField({
  onCreate,
  onOpen,
  onClose,
}: {
  onCreate: (name: string) => Promise<Project>;
  onOpen: (id: ProjectId) => void;
  onClose: () => void;
}) {
  const [value, setValue] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const finished = useRef(false);

  const finish = (submit: boolean) => {
    if (finished.current) return;
    const name = value.trim();
    if (!submit || name === "") {
      finished.current = true;
      onClose();
      return;
    }
    finished.current = true;
    onCreate(name).then(
      (project) => {
        onOpen(project.id);
        onClose();
      },
      (e: unknown) => {
        finished.current = false;
        setProblem(errorText(e));
      },
    );
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      finish(true);
    } else if (e.key === "Escape") {
      e.preventDefault();
      finish(false);
    }
  };

  return (
    <>
      <input
        className="page-item__rename"
        aria-label="Project name"
        value={value}
        maxLength={60}
        autoFocus
        onChange={(e) => {
          setValue(e.target.value);
        }}
        onKeyDown={onKeyDown}
        onBlur={() => {
          finish(true);
        }}
      />
      {problem !== null && (
        <p className="page-item__problem" role="alert">
          {problem}
        </p>
      )}
    </>
  );
}

function PageItem({
  item,
  projects,
  selected,
  onSelect,
  onPrint,
  onRename,
  onMove,
  onAskDelete,
}: {
  item: ConversationSummary;
  projects: Project[];
  selected: boolean;
  onSelect: (id: ConversationId) => void;
  onPrint: (id: ConversationId) => void;
  onRename: (id: ConversationId, title: string) => Promise<void>;
  onMove: (id: ConversationId, projectId: ProjectId | null) => Promise<void>;
  onAskDelete: (item: ConversationSummary) => void;
}) {
  const [renaming, setRenaming] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const openButton = useRef<HTMLButtonElement>(null);

  const startExport = (format: ExportFormat) => {
    setProblem(null);
    setNote(null);
    exportPage(item, format).then(
      (name) => {
        if (name === null) return;
        setNote(`Saved ${name}`);
        setTimeout(() => {
          setNote(null);
        }, 6000);
      },
      (e: unknown) => {
        setProblem(errorText(e));
      },
    );
  };

  const done = (title: string | null) => {
    setRenaming(false);
    requestAnimationFrame(() => openButton.current?.focus());
    if (title === null || title.trim() === "" || title.trim() === item.title) return;
    onRename(item.id, title).catch((e: unknown) => {
      setProblem(errorText(e));
    });
  };

  const startRename = () => {
    setProblem(null);
    setRenaming(true);
  };

  const move = (projectId: ProjectId | null) => {
    setProblem(null);
    onMove(item.id, projectId).catch((e: unknown) => {
      setProblem(errorText(e));
    });
  };

  if (renaming) {
    return (
      <li className="page-item" data-selected={selected}>
        <RenameField title={item.title} onDone={done} />
      </li>
    );
  }

  return (
    <li className="page-item" data-selected={selected}>
      <ContextMenu.Root>
        <ContextMenu.Trigger asChild>
          <div className="page-item__row">
            <button
              ref={openButton}
              type="button"
              className="page-item__open"
              aria-current={selected ? "page" : undefined}
              title={item.title}
              onClick={() => {
                onSelect(item.id);
              }}
              onKeyDown={(e) => {
                if (e.key === "F2") {
                  e.preventDefault();
                  startRename();
                } else if (e.key === "Delete") {
                  e.preventDefault();
                  onAskDelete(item);
                }
              }}
            >
              {item.title}
            </button>
            <DropdownMenu.Root>
              <DropdownMenu.Trigger asChild>
                <button
                  type="button"
                  className="page-item__more icon-button icon-button--small"
                  aria-label={`More for ${item.title}`}
                  title="Rename, move, export, print or delete"
                >
                  <Icon.Ellipsis size={15} />
                </button>
              </DropdownMenu.Trigger>
              <DropdownMenu.Portal>
                <DropdownMenu.Content className="menu" align="start" sideOffset={4}>
                  <DropdownMenu.Item className="menu__item" onSelect={startRename}>
                    <Icon.Pencil size={15} />
                    Rename
                  </DropdownMenu.Item>
                  <DropdownMenu.Sub>
                    <DropdownMenu.SubTrigger className="menu__item">
                      <Icon.Folder size={15} />
                      Move to project
                    </DropdownMenu.SubTrigger>
                    <DropdownMenu.Portal>
                      <DropdownMenu.SubContent className="menu" sideOffset={4}>
                        {projects.length === 0 ? (
                          <DropdownMenu.Item className="menu__item" disabled>
                            No projects yet
                          </DropdownMenu.Item>
                        ) : (
                          projects.map((p) => (
                            <DropdownMenu.Item
                              key={p.id}
                              className="menu__item"
                              disabled={p.id === item.projectId}
                              onSelect={() => {
                                move(p.id);
                              }}
                            >
                              {p.id === item.projectId && <Icon.Check size={15} />}
                              {p.name}
                            </DropdownMenu.Item>
                          ))
                        )}
                      </DropdownMenu.SubContent>
                    </DropdownMenu.Portal>
                  </DropdownMenu.Sub>
                  {item.projectId !== null && (
                    <DropdownMenu.Item
                      className="menu__item"
                      onSelect={() => {
                        move(null);
                      }}
                    >
                      <Icon.X size={15} />
                      Remove from project
                    </DropdownMenu.Item>
                  )}
                  <DropdownMenu.Item
                    className="menu__item"
                    onSelect={() => {
                      startExport("markdown");
                    }}
                  >
                    <Icon.Download size={15} />
                    Export as Markdown
                  </DropdownMenu.Item>
                  <DropdownMenu.Item
                    className="menu__item"
                    onSelect={() => {
                      startExport("json");
                    }}
                  >
                    <Icon.Download size={15} />
                    Export as JSON
                  </DropdownMenu.Item>
                  <DropdownMenu.Item
                    className="menu__item"
                    onSelect={() => {
                      onPrint(item.id);
                    }}
                  >
                    <Icon.Printer size={15} />
                    Print or save as PDF
                  </DropdownMenu.Item>
                  <DropdownMenu.Item
                    className="menu__item"
                    data-danger=""
                    onSelect={() => {
                      onAskDelete(item);
                    }}
                  >
                    <Icon.Trash size={15} />
                    Delete
                  </DropdownMenu.Item>
                </DropdownMenu.Content>
              </DropdownMenu.Portal>
            </DropdownMenu.Root>
          </div>
        </ContextMenu.Trigger>
        <ContextMenu.Portal>
          <ContextMenu.Content className="menu">
            <ContextMenu.Item className="menu__item" onSelect={startRename}>
              <Icon.Pencil size={15} />
              Rename
              <span className="menu__key">F2</span>
            </ContextMenu.Item>
            <ContextMenu.Sub>
              <ContextMenu.SubTrigger className="menu__item">
                <Icon.Folder size={15} />
                Move to project
              </ContextMenu.SubTrigger>
              <ContextMenu.Portal>
                <ContextMenu.SubContent className="menu" sideOffset={4}>
                  {projects.length === 0 ? (
                    <ContextMenu.Item className="menu__item" disabled>
                      No projects yet
                    </ContextMenu.Item>
                  ) : (
                    projects.map((p) => (
                      <ContextMenu.Item
                        key={p.id}
                        className="menu__item"
                        disabled={p.id === item.projectId}
                        onSelect={() => {
                          move(p.id);
                        }}
                      >
                        {p.id === item.projectId && <Icon.Check size={15} />}
                        {p.name}
                      </ContextMenu.Item>
                    ))
                  )}
                </ContextMenu.SubContent>
              </ContextMenu.Portal>
            </ContextMenu.Sub>
            {item.projectId !== null && (
              <ContextMenu.Item
                className="menu__item"
                onSelect={() => {
                  move(null);
                }}
              >
                <Icon.X size={15} />
                Remove from project
              </ContextMenu.Item>
            )}
            <ContextMenu.Item
              className="menu__item"
              onSelect={() => {
                startExport("markdown");
              }}
            >
              <Icon.Download size={15} />
              Export as Markdown
            </ContextMenu.Item>
            <ContextMenu.Item
              className="menu__item"
              onSelect={() => {
                startExport("json");
              }}
            >
              <Icon.Download size={15} />
              Export as JSON
            </ContextMenu.Item>
            <ContextMenu.Item
              className="menu__item"
              onSelect={() => {
                onPrint(item.id);
              }}
            >
              <Icon.Printer size={15} />
              Print or save as PDF
              <span className="menu__key">Ctrl+P</span>
            </ContextMenu.Item>
            <ContextMenu.Item
              className="menu__item"
              data-danger=""
              onSelect={() => {
                onAskDelete(item);
              }}
            >
              <Icon.Trash size={15} />
              Delete
              <span className="menu__key">Del</span>
            </ContextMenu.Item>
          </ContextMenu.Content>
        </ContextMenu.Portal>
      </ContextMenu.Root>
      {problem && (
        <p className="page-item__problem" role="alert">
          {problem}
        </p>
      )}
      {note && (
        <p className="page-item__note" role="status">
          {note}
        </p>
      )}
    </li>
  );
}

function DeleteDialog({
  item,
  onCancel,
  onConfirm,
}: {
  item: ConversationSummary | null;
  onCancel: () => void;
  onConfirm: (id: ConversationId) => Promise<void>;
}) {
  const [problem, setProblem] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const title = item?.title ?? "";

  return (
    <AlertDialog.Root
      open={item !== null}
      onOpenChange={(open) => {
        if (!open) {
          setProblem(null);
          onCancel();
        }
      }}
    >
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="dialog__overlay" />
        <AlertDialog.Content className="dialog">
          <AlertDialog.Title className="dialog__title">Delete this page?</AlertDialog.Title>
          <AlertDialog.Description className="dialog__body">
            &ldquo;{title}&rdquo; and everything written on it will be removed from this computer.
            This cannot be undone.
          </AlertDialog.Description>
          {problem && (
            <p className="dialog__problem" role="alert">
              {problem}
            </p>
          )}
          <div className="dialog__actions">
            <AlertDialog.Cancel className="text-button">Keep it</AlertDialog.Cancel>
            <button
              type="button"
              className="danger-button"
              disabled={working}
              onClick={() => {
                if (!item) return;
                setWorking(true);
                onConfirm(item.id)
                  .then(() => {
                    setProblem(null);
                  })
                  .catch((e: unknown) => {
                    setProblem(errorText(e));
                  })
                  .finally(() => {
                    setWorking(false);
                  });
              }}
            >
              Delete page
            </button>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

export function ConversationList({
  items,
  projects,
  loading,
  error,
  search,
  onSearch,
  selectedId,
  selectedProjectId,
  onSelect,
  onOpenProject,
  onPrint,
  onRename,
  onCreateProject,
  onMove,
  onDelete,
  now,
}: ConversationListProps) {
  const [deleting, setDeleting] = useState<ConversationSummary | null>(null);
  const [creatingProject, setCreatingProject] = useState(false);
  /** Projects the person opened or closed by hand; the rest follow the selected page. */
  const [expanded, setExpanded] = useState<Map<ProjectId, boolean>>(() => new Map());
  const searching = search.trim() !== "";
  const selectedProject = items.find((i) => i.id === selectedId)?.projectId ?? null;
  const groups = groupByDate(
    searching ? items : items.filter((i) => i.projectId === null),
    now ?? new Date(),
  );

  const isOpen = (id: ProjectId) => expanded.get(id) ?? selectedProject === id;

  const toggle = (id: ProjectId) => {
    setExpanded((current) => new Map(current).set(id, !isOpen(id)));
  };

  let body;
  if (loading && items.length === 0) {
    body = (
      <div className="pages__skeleton" aria-busy="true" aria-label="Loading pages">
        <span />
        <span />
        <span />
      </div>
    );
  } else if (error) {
    body = <p className="pages__hint">{error}</p>;
  } else {
    body = (
      <>
        {!searching && (
          <section className="pages__group pages__projects" aria-label="Projects">
            <div className="pages__projects-head">
              <h2 className="pages__label">Projects</h2>
              <button
                type="button"
                className="icon-button icon-button--small"
                aria-label="New project"
                title="New project"
                onClick={() => {
                  setCreatingProject(true);
                }}
              >
                <Icon.Plus size={14} />
              </button>
            </div>
            {creatingProject && (
              <NewProjectField
                onCreate={onCreateProject}
                onOpen={onOpenProject}
                onClose={() => {
                  setCreatingProject(false);
                }}
              />
            )}
            {projects.length > 0 && (
              <ul className="pages__list">
                {projects.map((project) => {
                  const projectPages = items.filter((i) => i.projectId === project.id);
                  const open = isOpen(project.id);
                  return (
                    <li key={project.id} className="project-item">
                      <button
                        type="button"
                        className="project-item__toggle icon-button icon-button--small"
                        data-open={open ? "true" : "false"}
                        aria-label={
                          open ? `Hide pages in ${project.name}` : `Show pages in ${project.name}`
                        }
                        aria-expanded={open}
                        onClick={() => {
                          toggle(project.id);
                        }}
                      >
                        <Icon.ChevronRight size={14} />
                      </button>
                      <button
                        type="button"
                        className="page-item__open"
                        aria-current={project.id === selectedProjectId ? "page" : undefined}
                        title={project.name}
                        onClick={() => {
                          onOpenProject(project.id);
                        }}
                      >
                        <Icon.Folder size={15} className="project-item__folder" />
                        {project.name}
                      </button>
                      {open &&
                        (projectPages.length === 0 ? (
                          <p className="pages__hint">No pages yet.</p>
                        ) : (
                          <ul className="pages__list project-item__pages">
                            {projectPages.map((item) => (
                              <PageItem
                                key={item.id}
                                item={item}
                                projects={projects}
                                selected={item.id === selectedId}
                                onSelect={onSelect}
                                onPrint={onPrint}
                                onRename={onRename}
                                onMove={onMove}
                                onAskDelete={setDeleting}
                              />
                            ))}
                          </ul>
                        ))}
                    </li>
                  );
                })}
              </ul>
            )}
          </section>
        )}
        {groups.length > 0
          ? groups.map((g) => (
              <section key={g.label} className="pages__group" aria-label={g.label}>
                <h2 className="pages__label">{g.label}</h2>
                <ul className="pages__list">
                  {g.items.map((item) => (
                    <PageItem
                      key={item.id}
                      item={item}
                      projects={projects}
                      selected={item.id === selectedId}
                      onSelect={onSelect}
                      onPrint={onPrint}
                      onRename={onRename}
                      onMove={onMove}
                      onAskDelete={setDeleting}
                    />
                  ))}
                </ul>
              </section>
            ))
          : (searching || items.length === 0) && (
              <p className="pages__hint">
                {searching
                  ? `Nothing matches “${search.trim()}”.`
                  : "Your pages will show up here."}
              </p>
            )}
      </>
    );
  }

  return (
    <div className="pages">
      <label className="pages__search">
        <Icon.Search size={15} className="pages__search-icon" />
        <input
          type="search"
          className="pages__search-input"
          aria-label="Search pages"
          placeholder="Search pages"
          value={search}
          onChange={(e) => {
            onSearch(e.target.value);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape" && search !== "") {
              e.preventDefault();
              onSearch("");
            }
          }}
        />
      </label>
      <div className="pages__scroll">{body}</div>
      <DeleteDialog
        item={deleting}
        onCancel={() => {
          setDeleting(null);
        }}
        onConfirm={async (id) => {
          await onDelete(id);
          setDeleting(null);
        }}
      />
    </div>
  );
}
