import { useCallback, useEffect, useState } from "react";
import { commands, type ConversationId, type Project, type ProjectId } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";

/**
 * The projects, loaded once and refreshed after every change. A failed load
 * shows in `error`; actions reject with the original error so callers can
 * show `errorText` themselves.
 */
export function useProjects() {
  const [items, setItems] = useState<Project[]>([]);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setItems(await commands.listProjects());
      setError(null);
    } catch (e) {
      setError(errorText(e));
    }
  }, []);

  useEffect(() => {
    const timer = setTimeout(() => {
      void refresh();
    }, 0);
    return () => {
      clearTimeout(timer);
    };
  }, [refresh]);

  const create = useCallback(
    async (name: string) => {
      const project = await commands.createProject(name);
      await refresh();
      return project;
    },
    [refresh],
  );

  const rename = useCallback(
    async (id: ProjectId, name: string) => {
      await commands.renameProject(id, name);
      await refresh();
    },
    [refresh],
  );

  const setInstructions = useCallback(
    async (id: ProjectId, text: string) => {
      const project = await commands.setProjectInstructions(id, text);
      await refresh();
      return project;
    },
    [refresh],
  );

  const remove = useCallback(
    async (id: ProjectId) => {
      await commands.deleteProject(id);
      await refresh();
    },
    [refresh],
  );

  const moveTo = useCallback(
    async (conversationId: ConversationId, projectId: ProjectId | null) => {
      await commands.setConversationProject(conversationId, projectId);
      await refresh();
    },
    [refresh],
  );

  return { items, error, refresh, create, rename, setInstructions, remove, moveTo };
}
