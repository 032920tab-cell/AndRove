// The worker pushes a full list every 500 ms. Only query a snapshot when
// updates have gone quiet during a join; never let it supersede a newer push.
export function joinWatch<T>(
  read: () => Promise<T[] | null>,
  apply: (rows: T[]) => void,
  waiting: () => boolean,
  now = () => performance.now(),
  visible = () => true,
) {
  let last = now();
  let revision = 0;
  let epoch = 0;
  let reading = false;
  let launchUntil = 0;
  // Background tabs may not run a single timer before the deadline.
  // Reserve a first visible read and one retry until an update arrives.
  let recoveryReads = 0;
  return {
    launched() {
      // A batch is accepted before the worker appears. Allow a short
      // recovery window even when the first instance event is lost.
      launchUntil = now() + 30_000;
      recoveryReads = 2;
      last = now();
      epoch++;
    },
    pushed() {
      recoveryReads = 0;
      last = now();
      revision++;
    },
    gap() {
      // A lagged socket loses arbitrary events, not just console lines.
      // Allow the buffered full list to catch up before issuing a read.
      // Repeated gaps must not postpone or invalidate an in-flight refresh.
      recoveryReads = Math.max(recoveryReads, 2);
    },
    reconnected() {
      // The last push (including a finished join) may have been lost.
      // Invalidate reads started on the old socket and recover even if
      // the local list is empty or all its entries appear ready.
      epoch++;
      recoveryReads = 2;
      last = now() - 4000;
    },
    revision: () => revision,
    async check() {
      if (reading || now() - last < 4000 || !visible()) return;
      const recovering = recoveryReads > 0 || now() < launchUntil;
      if (!recovering && !waiting()) return;
      const before = revision;
      const started = epoch;
      reading = true;
      try {
        const rows = await read();
        if (revision !== before || started !== epoch || !visible()) return;
        if (rows && (recovering || waiting())) {
          revision++;
          last = now();
          recoveryReads = 0;
          apply(rows);
        }
      } catch {
        // A failed snapshot says nothing about the worker. Keep the last list.
      } finally {
        reading = false;
        if (started === epoch && revision === before) {
          if (visible() && recoveryReads > 0) recoveryReads--;
          last = now();
        }
      }
    },
  };
}
