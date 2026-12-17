// The worker pushes a full list every 500 ms. Only query a snapshot when
// updates have gone quiet during a join; never let it supersede a newer push.
export function joinWatch<T>(
  read: () => Promise<T[] | null>,
  apply: (rows: T[]) => void,
  waiting: () => boolean,
  now = () => performance.now(),
) {
  let last = now();
  let revision = 0;
  let reading = false;
  return {
    pushed() {
      last = now();
      revision++;
    },
    revision: () => revision,
    async check() {
      if (reading || now() - last < 4000 || !waiting()) return;
      const before = revision;
      reading = true;
      try {
        const rows = await read();
        if (rows && revision === before && waiting()) apply(rows);
      } catch {
        // A failed snapshot says nothing about the worker. Keep the last list.
      } finally {
        last = now();
        reading = false;
      }
    },
  };
}
