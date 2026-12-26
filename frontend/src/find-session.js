// Links carry the full session id; some older ones carry its first 8 characters.
export const findSession = (sessions, id) => 
  sessions.find((s) => s.fullId === id) || sessions.find((s) => s.id === id) || null;
