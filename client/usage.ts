async function usage(): Promise<void> {
  const room = await lobby.join("snake", { name: "Ann" });
  room.on("message", (from, data) => {
    const sender: number = from;
    const payload: unknown = data;
    void sender;
    void payload;
  });
  room.send({ x: 4, y: 7 });
  const rank: number = (await lobby.score("snake", 1840)).rank;
  const top = await lobby.top("snake", { days: 7 });
  const first: string | undefined = top.scores[0]?.name;
  void rank;
  void first;
}
void usage;
