import * as AlertDialog from "@radix-ui/react-alert-dialog";
import { useId, useState, type KeyboardEvent } from "react";
import type { ConversationId, ConversationSummary, Project } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";
import { FolderSection } from "./FolderSection";
import "./projects.css";

/**
 * One project: its name, the instructions added to every page in it, the
 * pages themselves and a way to delete the project without losing them.
 */
export function ProjectView({
  project,
  pages,
  onNewPage,
  onOpenPage,
  onRename,
  onSetInstructions,
  onFolderChanged,
  onDelete,
}: {
  project: Project;
  pages: ConversationSummary[];
  onNewPage: () => void;
  onOpenPage: (id: ConversationId) => void;
  onRename: (name: string) => Promise<void>;
  onSetInstructions: (text: string) => Promise<Project>;
  onFolderChanged: (p: Project) => void;
  onDelete: () => Promise<void>;
}) {
  const instructionsId = useId();
  const [shownId, setShownId] = useState(project.id);
  const [name, setName] = useState(project.name);
  const [savedName, setSavedName] = useState(project.name);
  const [nameProblem, setNameProblem] = useState<string | null>(null);
  const [instructions, setInstructions] = useState(project.instructions);
  const [savedInstructions, setSavedInstructions] = useState(project.instructions);
  const [instructionsProblem, setInstructionsProblem] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [saving, setSaving] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [deleteProblem, setDeleteProblem] = useState<string | null>(null);
  const [working, setWorking] = useState(false);

  // Another project: replace everything on screen with its own details.
  if (shownId !== project.id) {
    setShownId(project.id);
    setName(project.name);
    setSavedName(project.name);
    setNameProblem(null);
    setInstructions(project.instructions);
    setSavedInstructions(project.instructions);
    setInstructionsProblem(null);
    setSaved(false);
    setSaving(false);
    setConfirming(false);
    setDeleteProblem(null);
    setWorking(false);
  }

  const saveName = () => {
    const trimmed = name.trim();
    if (trimmed === savedName) {
      setName(trimmed);
      setNameProblem(null);
      return;
    }
    if (trimmed === "") {
      setName(savedName);
      setNameProblem(null);
      return;
    }
    setNameProblem(null);
    onRename(trimmed).then(
      () => {
        setSavedName(trimmed);
        setName(trimmed);
      },
      (e: unknown) => {
        setNameProblem(errorText(e));
      },
    );
  };

  const nameKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      saveName();
    } else if (e.key === "Escape") {
      e.preventDefault();
      setName(savedName);
      setNameProblem(null);
    }
  };

  const changed = instructions !== savedInstructions;

  const saveInstructions = () => {
    if (!changed || saving) return;
    setSaved(false);
    setInstructionsProblem(null);
    setSaving(true);
    onSetInstructions(instructions)
      .then(
        (p) => {
          setSavedInstructions(p.instructions);
          setSaved(true);
        },
        (e: unknown) => {
          setInstructionsProblem(errorText(e));
        },
      )
      .finally(() => {
        setSaving(false);
      });
  };

  const remove = () => {
    setDeleteProblem(null);
    setWorking(true);
    onDelete()
      .catch((e: unknown) => {
        setDeleteProblem(errorText(e));
      })
      .finally(() => {
        setWorking(false);
      });
  };

  return (
    <div className="project">
      <h2 className="project__name">
        <input
          aria-label="Project name"
          maxLength={60}
          value={name}
          onChange={(e) => {
            setName(e.target.value);
          }}
          onKeyDown={nameKeyDown}
          onBlur={saveName}
        />
      </h2>
      {nameProblem !== null && (
        <p className="settings-problem" role="alert">
          {nameProblem}
        </p>
      )}

      <button type="button" className="primary-button project__new" onClick={onNewPage}>
        <Icon.Plus size={15} />
        New page in this project
      </button>

      <div className="project__block">
        <label className="setting__label" htmlFor={instructionsId}>
          Instructions for this project
        </label>
        <p className="setting__help">
          Added to every page in this project, before your own messages. Leave empty for none.
        </p>
        <textarea
          id={instructionsId}
          className="about__input project__instructions"
          rows={6}
          maxLength={2000}
          value={instructions}
          onChange={(e) => {
            setInstructions(e.target.value);
            setSaved(false);
          }}
        />
        <p className="setting__help">{instructions.length} of 2000</p>
        <div className="project__save-row">
          <button
            type="button"
            className="secondary-button"
            disabled={!changed || saving}
            onClick={saveInstructions}
          >
            Save
          </button>
          {saved && (
            <p className="settings-note" role="status">
              Saved.
            </p>
          )}
        </div>
        {instructionsProblem !== null && (
          <p className="settings-problem" role="alert">
            {instructionsProblem}
          </p>
        )}
      </div>

      <FolderSection project={project} onChanged={onFolderChanged} />

      <h3 className="project__sub">Pages</h3>
      {pages.length === 0 ? (
        <p className="setting__help">No pages yet. Start one with New page in this project.</p>
      ) : (
        <ul className="project__pages">
          {pages.map((p) => (
            <li key={p.id}>
              <button
                type="button"
                className="project__page"
                title={p.title}
                onClick={() => {
                  onOpenPage(p.id);
                }}
              >
                {p.title}
              </button>
            </li>
          ))}
        </ul>
      )}

      <AlertDialog.Root
        open={confirming}
        onOpenChange={(open) => {
          setConfirming(open);
          if (!open) setDeleteProblem(null);
        }}
      >
        <AlertDialog.Trigger asChild>
          <button type="button" className="text-button project__delete" data-danger="">
            Delete project
          </button>
        </AlertDialog.Trigger>
        <AlertDialog.Portal>
          <AlertDialog.Overlay className="dialog__overlay" />
          <AlertDialog.Content className="dialog">
            <AlertDialog.Title className="dialog__title">Delete this project?</AlertDialog.Title>
            <AlertDialog.Description className="dialog__body">
              {project.pageCount === 0 ? (
                <>&ldquo;{name}&rdquo; will be removed.</>
              ) : (
                <>
                  &ldquo;{name}&rdquo; will be removed. Its pages are kept and move out of the
                  project.
                </>
              )}
            </AlertDialog.Description>
            {deleteProblem !== null && (
              <p className="dialog__problem" role="alert">
                {deleteProblem}
              </p>
            )}
            <div className="dialog__actions">
              <AlertDialog.Cancel className="text-button">Keep it</AlertDialog.Cancel>
              <button type="button" className="danger-button" disabled={working} onClick={remove}>
                Delete project
              </button>
            </div>
          </AlertDialog.Content>
        </AlertDialog.Portal>
      </AlertDialog.Root>
    </div>
  );
}
