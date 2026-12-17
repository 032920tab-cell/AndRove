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
  let launches = 0;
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
      launches++;
    },
    pushed() {
      recoveryReads = 0;
      last = now();
      revision++;
    },
    revision: () => revision,
    async check() {
      if (reading || now() - last < 4000 || !visible()) return;
      const recovering = recoveryReads > 0 || now() < launchUntil;
      if (!recovering && !waiting()) return;
      const before = revision;
      const launch = launches;
      reading = true;
      try {
        const rows = await read();
        if (revision !== before || launch !== launches || !visible()) return;
        if (rows && (recovering || waiting())) {
          recoveryReads = 0;
          apply(rows);
        }
      } catch {
        // A failed snapshot says nothing about the worker. Keep the last list.
      } finally {
        if (launch === launches && visible() && recoveryReads > 0) recoveryReads--;
        last = now();
        reading = false;
      }
    },
  };
}
