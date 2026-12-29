interface LobbyPlayer {
  id: number;
  name: string;
  here: boolean;
}

interface LobbyMeta {
  seq: number;
  to: string;
}

interface LobbyEvents {
  message: [from: number, data: unknown, meta: LobbyMeta];
  join: [player: LobbyPlayer];
  leave: [player: LobbyPlayer];
  away: [player: LobbyPlayer];
  back: [player: LobbyPlayer];
  host: [id: number];
  reconnecting: [];
  reconnected: [];
  problem: [type: string, message: string];
  refused: [data: unknown, type: string, message: string];
  close: [reason: "left" | "gone" | "elsewhere"];
}

interface LobbyJoinOptions {
  name?: string;
  code?: string;
  public?: boolean;
}

interface LobbyRoomInfo {
  code: string;
  players: number;
  max: number;
}

interface LobbyScore {
  name: string;
  value: number;
  at: string;
}

declare class LobbyRoom {
  readonly game: string;
  code: string;
  you: number;
  name: string;
  host: number;
  players: LobbyPlayer[];
  connected: boolean;
  lastSeq: number;
  readonly isHost: boolean;
  on<K extends keyof LobbyEvents>(event: K, listener: (...args: LobbyEvents[K]) => void): () => void;
  off<K extends keyof LobbyEvents>(event: K, listener: (...args: LobbyEvents[K]) => void): void;
  readonly waiting: number;
  send(data: unknown, to?: "all" | "host" | number): boolean;
  state(data: unknown, to?: "all" | "host" | number): boolean;
  leave(): void;
}

declare class LobbyError extends Error {
  readonly type: string;
  readonly status: number;
}

declare const lobby: {
  server: string;
  join(game: string, options?: LobbyJoinOptions): Promise<LobbyRoom>;
  resume(game: string): Promise<LobbyRoom | null>;
  rooms(game: string, options?: { cursor?: string; limit?: number }): Promise<{ rooms: LobbyRoomInfo[]; next: string | null }>;
  score(game: string, value: number, options?: { name?: string }): Promise<{ rank: number }>;
  top(game: string, options?: { days?: number; limit?: number; cursor?: string }): Promise<{ scores: LobbyScore[]; next: string | null }>;
  name(): Promise<string>;
  readonly LobbyError: typeof LobbyError;
};
