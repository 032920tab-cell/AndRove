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
  const needed = () => visible() && (now() < launchUntil || waiting());
  return {
    launched() {
      // A batch is accepted before the worker appears. Allow a short
      // recovery window even when the first instance event is lost.
      launchUntil = now() + 30_000;
      last = now();
      launches++;
    },
    pushed() {
      last = now();
      revision++;
    },
    revision: () => revision,
    async check() {
      if (reading || now() - last < 4000 || !needed()) return;
      const before = revision;
      const launch = launches;
      reading = true;
      try {
        const rows = await read();
        if (rows && revision === before && launch === launches && needed()) apply(rows);
      } catch {
        // A failed snapshot says nothing about the worker. Keep the last list.
      } finally {
        last = now();
        reading = false;
      }
    },
  };
}
