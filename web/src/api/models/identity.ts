import { type Json, FormatError, bool, int, list, obj, objOrNull, str, strOrNull, strings, time, timeOrNull } from './decode';

// ---- Identity ---------------------------------------------------------------

export interface User {
  id: string;
  email: string;
  name: string;
  isAdmin: boolean;
}

export const decodeUser = (j: Json): User => ({
  id: str(j, 'id', 'User'),
  email: str(j, 'email', 'User'),
  name: strOrNull(j, 'name') ?? '',
  isAdmin: bool(j, 'is_admin'),
});

export const displayName = (u: User): string => u.name || u.email;

export interface Space {
  id: string;
  name: string;
  externalId: string | null;
}

export const decodeSpace = (j: Json): Space => ({
  id: str(j, 'id', 'Space'),
  name: str(j, 'name', 'Space'),
  externalId: strOrNull(j, 'external_id'),
});

/**
 * A saved view of the board: a name over the board's filters, its address
 * parameters by key. `space` and `project` hold `all` for every one. Shared: the org's
 * staff read it; else the reader's own.
 */
export interface SavedView {
  id: string;
  name: string;
  filter: Record<string, string>;
  shared: boolean;
  position: number;
}

export const decodeSavedView = (j: Json): SavedView => {
  const f = obj(j, 'filter', 'SavedView');
  return {
    id: str(j, 'id', 'SavedView'),
    name: str(j, 'name', 'SavedView'),
    filter: Object.fromEntries(Object.entries(f).filter((e): e is [string, string] => typeof e[1] === 'string')),
    shared: bool(j, 'shared'),
    position: int(j, 'position', 'SavedView'),
  };
};

export const spaceOrNull = (j: Json, key: string): Space | null => {
  const c = objOrNull(j, key);
  return c ? decodeSpace(c) : null;
};

export interface Membership {
  /** The org key. */
  org: string;
  role: string;
  space: Space | null;
}

/** A session: `token` is null when it went into a cookie, out of reach of this code. */
export interface AuthResult {
  token: string | null;
  user: User;
}

export const decodeAuthResult = (j: Json): AuthResult => ({
  token: strOrNull(j, 'token'),
  user: decodeUser(obj(j, 'user', 'AuthResult')),
});

/** The password was right and the account has a second factor: `ticket` lasts five minutes, once. */
export interface MfaNeeded {
  mfaRequired: true;
  ticket: string;
  /** `passkey`, `totp`, `recovery_code`. */
  methods: string[];
}

/** What `/auth/login` answers. */
export type SignInAnswer = AuthResult | MfaNeeded;

export const isMfaNeeded = (a: SignInAnswer): a is MfaNeeded => 'mfaRequired' in a;

export const decodeSignInAnswer = (j: Json): SignInAnswer =>
  j['mfa_required'] === true
    ? { mfaRequired: true, ticket: str(j, 'ticket', 'MfaNeeded'), methods: strings(j, 'methods') }
    : decodeAuthResult(j);

export interface Me {
  user: User;
  memberships: Membership[];
  /** The board holds this person at enrolment until they have a second factor. */
  mustEnrolMfa: boolean;
}

export const decodeMe = (j: Json): Me => ({
  user: decodeUser(obj(j, 'user', 'Me')),
  memberships: list(j, 'memberships', (m) => ({
    org: str(m, 'org', 'Membership'),
    role: str(m, 'role', 'Membership'),
    space: spaceOrNull(m, 'space'),
  })),
  mustEnrolMfa: bool(j, 'must_enrol_mfa'),
});

// ---- Account security ------------------------------------------------

/** The password again, and a code when the board asks for one, before a security change. */
export interface Confirm {
  password: string;
  code?: string;
}

/** Where the caller is signed in. */
export interface AccountSession {
  id: string;
  createdAt: Date;
  lastSeenAt: Date;
  expiresAt: Date;
  ip: string | null;
  userAgent: string | null;
  /** The session this request came from. */
  current: boolean;
  /**
   * `device` for a terminal signed in through the app, `mcp` for an MCP client,
   * `phone` for the native app's refreshing session, else `sign_in`.
   */
  kind: string;
  /** What a device session's terminal, an MCP client or a phone called itself. */
  name: string | null;
}

export const decodeAccountSession = (j: Json): AccountSession => ({
  id: str(j, 'id', 'Session'),
  createdAt: time(j, 'created_at', 'Session'),
  lastSeenAt: time(j, 'last_seen_at', 'Session'),
  expiresAt: time(j, 'expires_at', 'Session'),
  ip: strOrNull(j, 'ip'),
  userAgent: strOrNull(j, 'user_agent'),
  current: bool(j, 'current'),
  kind: strOrNull(j, 'kind') ?? 'sign_in',
  name: strOrNull(j, 'name'),
});

/** A terminal asking to sign in, for its person to recognise and approve. */
export interface DeviceRequest {
  /** `BCDF-GHJK`, as the terminal shows it. */
  userCode: string;
  name: string;
  ip: string | null;
  userAgent: string | null;
  createdAt: Date;
  expiresAt: Date;
}

export const decodeDeviceRequest = (j: Json): DeviceRequest => ({
  userCode: str(j, 'user_code', 'DeviceRequest'),
  name: str(j, 'name', 'DeviceRequest'),
  ip: strOrNull(j, 'ip'),
  userAgent: strOrNull(j, 'user_agent'),
  createdAt: time(j, 'created_at', 'DeviceRequest'),
  expiresAt: time(j, 'expires_at', 'DeviceRequest'),
});

/** A code for a phone to scan: `qr` draws `payload`, one string of `0` and `1` per row. */
export interface NewPairing {
  id: string;
  /** What the QR code says: the board's address and the pairing's secret, as JSON. */
  payload: string;
  qr: string[];
  expiresAt: Date;
}

export const decodeNewPairing = (j: Json): NewPairing => ({
  id: str(j, 'id', 'NewPairing'),
  payload: str(j, 'payload', 'NewPairing'),
  qr: strings(j, 'qr'),
  expiresAt: time(j, 'expires_at', 'NewPairing'),
});

export type PairingStatus = 'waiting' | 'asked' | 'approved' | 'denied';

/** Whether a phone asked with a pairing, and what it is while it waits for a decision. */
export interface Pairing {
  id: string;
  status: PairingStatus;
  expiresAt: Date;
  request: DeviceRequest | null;
}

const pairingStatuses: readonly PairingStatus[] = ['waiting', 'asked', 'approved', 'denied'];

export const decodePairing = (j: Json): Pairing => {
  const status = str(j, 'status', 'Pairing');
  if (!(pairingStatuses as readonly string[]).includes(status)) {
    throw new FormatError(`Pairing: unknown status "${status}"`);
  }
  const request = objOrNull(j, 'request');
  return {
    id: str(j, 'id', 'Pairing'),
    status: status as PairingStatus,
    expiresAt: time(j, 'expires_at', 'Pairing'),
    request: request ? decodeDeviceRequest(request) : null,
  };
};

/** An MCP client asking to connect as the person (OAuth), for them to recognise and approve. */
export interface ConnectRequest {
  id: string;
  /** What the client called itself when it registered: its own word, not proof. */
  clientName: string;
  /** Where the browser goes back to once decided. */
  redirectUri: string;
  ip: string | null;
  userAgent: string | null;
  createdAt: Date;
  expiresAt: Date;
}

export const decodeConnectRequest = (j: Json): ConnectRequest => ({
  id: str(j, 'id', 'ConnectRequest'),
  clientName: str(j, 'client_name', 'ConnectRequest'),
  redirectUri: str(j, 'redirect_uri', 'ConnectRequest'),
  ip: strOrNull(j, 'ip'),
  userAgent: strOrNull(j, 'user_agent'),
  createdAt: time(j, 'created_at', 'ConnectRequest'),
  expiresAt: time(j, 'expires_at', 'ConnectRequest'),
});

/** Where the browser goes once a connect request is decided: back to the client. */
export const decodeConnectRedirect = (j: Json): string => str(j, 'redirect_uri', 'ConnectDecided');

/** A sign-in or a security change on the caller's account. */
export interface AuthEvent {
  kind: string;
  ip: string | null;
  userAgent: string | null;
  at: Date;
}

export const decodeAuthEvent = (j: Json): AuthEvent => ({
  kind: str(j, 'kind', 'AuthEvent'),
  ip: strOrNull(j, 'ip'),
  userAgent: strOrNull(j, 'user_agent'),
  at: time(j, 'at', 'AuthEvent'),
});

export interface Passkey {
  id: string;
  name: string;
  createdAt: Date;
  lastUsedAt: Date | null;
}

/** What protects the caller's account, and what this board can offer. */
export interface MfaStatus {
  /** False for someone who arrived by handoff: nothing here can be changed. */
  hasPassword: boolean;
  totp: boolean;
  passkeys: Passkey[];
  /** How many are left. */
  recoveryCodes: number;
  totpAvailable: boolean;
  passkeysAvailable: boolean;
}

export const decodeMfaStatus = (j: Json): MfaStatus => ({
  hasPassword: bool(j, 'has_password'),
  totp: bool(j, 'totp'),
  passkeys: list(j, 'passkeys', (p) => ({
    id: str(p, 'id', 'Passkey'),
    name: str(p, 'name', 'Passkey'),
    createdAt: time(p, 'created_at', 'Passkey'),
    lastUsedAt: timeOrNull(p, 'last_used_at'),
  })),
  recoveryCodes: int(j, 'recovery_codes', 'MfaStatus'),
  totpAvailable: bool(j, 'totp_available'),
  passkeysAvailable: bool(j, 'passkeys_available'),
});

/** A seed to add to an authenticator; `qr` is its QR code, one string of `0` and `1` per row. */
export interface TotpSetup {
  secret: string;
  uri: string;
  qr: string[];
}

export const decodeTotpSetup = (j: Json): TotpSetup => ({
  secret: str(j, 'secret', 'TotpSetup'),
  uri: str(j, 'uri', 'TotpSetup'),
  qr: strings(j, 'qr'),
});

/** Recovery codes come with the first factor only, and are shown once. */
const recoveryCodesOrNull = (j: Json): string[] | null =>
  Array.isArray(j['recovery_codes']) ? strings(j, 'recovery_codes') : null;

export interface TotpConfirmed {
  recoveryCodes: string[] | null;
}

export const decodeTotpConfirmed = (j: Json): TotpConfirmed => ({ recoveryCodes: recoveryCodesOrNull(j) });

export interface PasskeyAdded {
  id: string;
  name: string;
  recoveryCodes: string[] | null;
}

export const decodePasskeyAdded = (j: Json): PasskeyAdded => ({
  id: str(j, 'id', 'PasskeyAdded'),
  name: str(j, 'name', 'PasskeyAdded'),
  recoveryCodes: recoveryCodesOrNull(j),
});
