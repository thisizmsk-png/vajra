// The Director-General's messages to this run's Run lead, in the Run lead's pane (bhishma steer verdict M4: the run's
// own record shows them). Read only: a held one is sent or dropped from the Director-General's chat, where its card is.
import { useEffect, useState } from "react";
import { Text } from "../../../components/ui/base";
import { S } from "../../../strings";
import { api } from "../../ipc";
import type { Relay } from "../../ipc";

/** `tick` is anything that changes when the run was read again (the crew tree): the list is read again with it. */
export function RunLeadMessages({ runId, tick }: { runId: string; tick: unknown }) {
  const [items, setItems] = useState<Relay[]>([]);
  useEffect(() => {
    let live = true;
    api.runRelays(runId).then((r) => { if (live) setItems(r.relays ?? []); }, () => { /* the pane shows nothing extra */ });
    return () => { live = false; };
  }, [runId, tick]);
  if (items.length === 0) return null;
  return (
    <section className="v-crew__lead-msgs" aria-label={S.crew.dgMessages}>
      <Text as="h3" variant="label">{S.crew.dgMessages}</Text>
      <ul className="v-crew__relays">
        {items.map((r) => (
          <li key={r.action_id} className="v-crew__relay">
            <p className="v-crew__relay-text">{r.text}</p>
            <Text variant="body-sm" muted>{S.dg.relay.state[r.state] ?? r.state}</Text>
          </li>
        ))}
      </ul>
    </section>
  );
}
