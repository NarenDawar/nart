import { useEffect, useState } from "react";
import { APP_NAME } from "../../brand";
import { commands, type AboutView } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { Icon } from "../../icons";
import { Switch } from "./Switch";

/** The "About you" settings: facts sent with every page, and memories saved from a page. */
export function AboutYou() {
  const [view, setView] = useState<AboutView | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [editing, setEditing] = useState<number | null>(null);
  const [editText, setEditText] = useState("");

  useEffect(() => {
    commands.aboutView().then(setView, (e: unknown) => {
      setProblem(errorText(e));
    });
  }, []);

  const apply = (call: Promise<AboutView>, done?: () => void) => {
    call.then(
      (v) => {
        setView(v);
        setProblem(null);
        done?.();
      },
      (e: unknown) => {
        setProblem(errorText(e));
      },
    );
  };

  if (view === null) {
    return problem === null ? null : (
      <p className="settings-problem" role="alert">
        {problem}
      </p>
    );
  }

  const facts = view.facts;
  const add = () => {
    const text = draft.trim();
    if (text === "" || facts.length >= view.maxFacts) return;
    apply(commands.addAboutFact(text), () => {
      setDraft("");
    });
  };

  const startEdit = (id: number, text: string) => {
    setEditing(id);
    setEditText(text);
  };

  const saveEdit = (id: number) => {
    const text = editText.trim();
    if (text === "") return;
    apply(commands.updateAboutFact(id, text), () => {
      setEditing(null);
    });
  };

  const remove = (id: number) => {
    apply(commands.deleteAboutFact(id), () => {
      setEditing((cur) => (cur === id ? null : cur));
    });
  };

  return (
    <>
      <Switch
        label={`Use what you've told ${APP_NAME} about yourself`}
        help="These facts are sent with every page, so you don't have to repeat them. They stay in your notebook on this computer."
        checked={view.enabled}
        onChange={(on) => {
          apply(commands.setAboutEnabled(on));
        }}
      />
      {facts.length === 0 ? (
        <p className="setting__help">Nothing yet. Add a fact below, or save one from a page.</p>
      ) : (
        <ul className="about__list">
          {facts.map((fact) => (
            <li className="about__fact" key={fact.id}>
              {editing === fact.id ? (
                <>
                  <input
                    className="about__input"
                    maxLength={view.maxChars}
                    aria-label="Edit fact"
                    value={editText}
                    autoFocus
                    onChange={(e) => {
                      setEditText(e.target.value);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        saveEdit(fact.id);
                      } else if (e.key === "Escape") {
                        e.preventDefault();
                        setEditing(null);
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="text-button text-button--primary"
                    disabled={editText.trim() === ""}
                    onClick={() => {
                      saveEdit(fact.id);
                    }}
                  >
                    Save
                  </button>
                  <button
                    type="button"
                    className="text-button"
                    onClick={() => {
                      setEditing(null);
                    }}
                  >
                    Cancel
                  </button>
                </>
              ) : (
                <>
                  <span className="about__text">{fact.text}</span>
                  <button
                    type="button"
                    className="icon-button"
                    aria-label={`Edit "${fact.text}"`}
                    title="Edit"
                    onClick={() => {
                      startEdit(fact.id, fact.text);
                    }}
                  >
                    <Icon.Pencil size={15} />
                  </button>
                  <button
                    type="button"
                    className="icon-button"
                    aria-label={`Delete "${fact.text}"`}
                    title="Delete"
                    onClick={() => {
                      remove(fact.id);
                    }}
                  >
                    <Icon.Trash size={15} />
                  </button>
                </>
              )}
            </li>
          ))}
        </ul>
      )}
      {problem !== null && (
        <p className="settings-problem" role="alert">
          {problem}
        </p>
      )}
      <div className="about__add">
        <input
          className="about__input"
          placeholder="For example: I'm vegetarian."
          maxLength={view.maxChars}
          aria-label="Add a fact"
          value={draft}
          onChange={(e) => {
            setDraft(e.target.value);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              add();
            }
          }}
        />
        <button
          type="button"
          className="secondary-button"
          disabled={draft.trim() === "" || facts.length >= view.maxFacts}
          onClick={add}
        >
          Add
        </button>
      </div>
      <p className="setting__help">
        {facts.length} of {view.maxFacts}
      </p>
    </>
  );
}
