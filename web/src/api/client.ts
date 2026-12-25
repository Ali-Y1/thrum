// One method per endpoint of docs/api.md the app uses.
// Paths are relative to `/api/v1`.

import {
  decodeAccountSession,
  decodeArtifact,
  decodeAttention,
  decodeAuthEvent,
  decodeAuthResult,
  decodeChat,
  decodeChatList,
  decodeChatMessage,
  decodeChatPage,
  decodeChatProposal,
  decodeChatSettings,
  decodeSavedView,
  decodeSpace,
  decodeConnectRedirect,
  decodeConnectRequest,
  decodeDeviceRequest,
  decodeNewPairing,
  decodePairing,
  decodeFileRef,
  decodeInsights,
  decodeItem,
  decodeItemSummary,
  decodeLesson,
  decodeList,
  decodeMe,
  decodeMember,
  decodeMemberChatLimits,
  decodeMessage,
  decodeMessagePage,
  decodeMfaStatus,
  decodeOrg,
  decodeOrgCreated,
  decodeDispatch,
  decodeOrgDetail,
  decodeOrgDecision,
  decodeOrgEvent,
  decodeOrgSecret,
  decodePasskeyAdded,
  decodeSignInAnswer,
  decodeTotpConfirmed,
  decodeTotpSetup,
  decodeGitHubConnect,
  decodeGitHubDisconnected,
  decodeGitHubView,
  decodeHistorySynced,
  decodeRekeyed,
  decodeConnection,
  decodeRoutine,
  decodeRoutineDetail,
  decodeRoutineFinding,
  decodeReviewFinding,
  decodeRoutineRun,
  decodeRoutineRunSummary,
  decodeProject,
  decodeRepository,
  decodeRunner,
  projectSwitches,
  decodeRunnerCreated,
  decodeSortProposal,
  decodeSortSettings,
  decodeEmbeddingsStatus,
  decodeRelatedTuning,
  decodeRelatedTuningView,
  decodeContextView,
  decodeContextProposal,
  decodeStationDetail,
  decodeStationView,
  decodeFeature,
  decodeFeatureMap,
  decodeFeatures,
  decodeItemFeatures,
  decodeUpkeep,
  decodeUpkeepRun,
  decodeMapChange,
  decodeMapEntry,
  decodeMapFlow,
  decodeSurvey,
  decodeSurveyRun,
  fileRefJson,
  FormatError,
  type AccountSession,
  type Artifact,
  type Attention,
  type AuthEvent,
  type AuthResult,
  type Chat,
  type ChatFile,
  type Confirm,
  type ConnectRequest,
  type DeviceRequest,
  type NewPairing,
  type Pairing,
  type ChatList,
  type ChatMessage,
  type ChatPage,
  type ChatProposal,
  type ChatSettings,
  type SavedView,
  type Space,
  type Contract,
  type FileRef,
  type Insights,
  type Item,
  type Dispatch,
  type SplitPart,
  type ItemSummary,
  type Json,
  type Lesson,
  type Me,
  type Member,
  type MemberChatLimits,
  type Message,
  type MessagePage,
  type MfaStatus,
  type Org,
  type OrgCreated,
  type OrgDetail,
  type OrgDecision,
  type OrgEvent,
  type OrgSecret,
  type PasskeyAdded,
  type SignInAnswer,
  type SortProposal,
  type SortSettings,
  type EmbeddingsStatus,
  type RelatedTuning,
  type RelatedTuningView,
  type ContextView,
  type ContextProposal,
  type GitHubConnect,
  type GitHubDisconnected,
  type GitHubView,
  type HistorySynced,
  type HmacSecret,
  type Rekeyed,
  type DecisionReply,
  type Project,
  type ProjectSettings,
  type Repository,
  type Runner,
  type RunnerCreated,
  type StationDetail,
  type StationView,
  type TotpConfirmed,
  type TotpSetup,
  type Routine,
  type Connection,
  type ConnectionBody,
  type RoutineBody,
  type RoutineDetail,
  type RoutineFinding,
  type ReviewFinding,
  type RoutineRun,
  type RoutineRunSummary,
  type EntryEdit,
  type DoctorSetting,
  type Feature,
  type FeatureMap,
  type Features,
  type ItemFeatures,
  type Upkeep,
  type UpkeepRun,
  type FlowEdit,
  type MapChange,
  type MapEntry,
  type MapFlow,
  type Survey,
  type SurveyRun,
  type SurveySettings,
} from './models';
import { isIdle } from '../shared/lib/idle';

/** An error from the thrum server (`{error, message, details}`), or from the network when status is 0. */
export class ApiError extends Error {
  constructor(
    /** The HTTP status; 0 when no response arrived. */
    readonly status: number,
    /** The machine name: `not_found`, `invalid`, `unauthenticated`, … */
    readonly error: string,
    message: string,
    /** One sentence per problem (a 422 lists each). */
    readonly details: string[] = [],
    /** The seconds of `Retry-After`; a 429 without it needs an administrator. */
    readonly retryAfter: number | null = null,
  ) {
    super(message);
  }

  get isUnauthenticated(): boolean {
    return this.status === 401;
  }

  /** A security change needs a second factor's code: ask for one and send it again. */
  get isFactorRequired(): boolean {
    return this.status === 403 && this.error === 'factor_required';
  }

  /** The board holds this person at enrolment until they have a second factor. */
  get isEnrolRequired(): boolean {
    return this.status === 403 && this.error === 'enrol_required';
  }

  get isNetwork(): boolean {
    return this.status === 0;
  }
}

/** The bytes of a file, with the media type the server sent. */
export interface FileDownload {
  blob: Blob;
  mediaType: string;
}

/** A value to set, or null to clear; an absent half is left as it is. */
export type Change<T> = { to: T | null } | undefined;

type Query = Record<string, string | number | null | undefined>;

interface Send {
  query?: Query;
  body?: unknown;
  auth?: boolean;
  signal?: AbortSignal;
}

const seg = encodeURIComponent;

/** A project's feature map, under which its entries and surveys are. */
const mapPath = (key: string, project: string) => `/orgs/${seg(key)}/projects/${seg(project)}/feature-map`;
const entryPath = (key: string, project: string, entry: string) => `${mapPath(key, project)}/entries/${seg(entry)}`;
const flowPath = (key: string, project: string, flow: string) => `${mapPath(key, project)}/flows/${seg(flow)}`;

/** True when [baseUrl] ('' included) is the origin this page came from. */
export function isSameOrigin(baseUrl: string): boolean {
  if (!baseUrl) return true;
  try {
    return new URL(baseUrl).origin === window.location.origin;
  } catch {
    return false;
  }
}

/** A second factor's code, when one was given; an empty one is no code. */
const withCode = (body: Json, code: string | undefined): Json => (code ? { ...body, code } : body);

export interface ThrumApiOptions {
  /** The server, e.g. `http://localhost:8080` (without `/api/v1`); '' is this origin. */
  baseUrl: string;
  token?: string | null;
  /** Milliseconds before a request is given up; long polls wait less than this. */
  timeout?: number;
  fetch?: typeof fetch;
  /** Whether nobody is at the app right now; tests choose. */
  idle?: () => boolean;
}

export class ThrumApi {
  readonly baseUrl: string;
  readonly token: string | null;
  /**
   * On the board's own origin the browser holds the session in a cookie; from
   * anywhere else the board cannot set one and this client carries a bearer token.
   */
  readonly usesCookie: boolean;
  /**
   * A new token the board gave this session, which stops the one held here working. Session
   * moves to it after the call. Only for a bearer client: a cookie changes by itself.
   */
  rotatedToken: string | null = null;
  private readonly timeout: number;
  private readonly fetchImpl: typeof fetch;
  private readonly idle: () => boolean;

  constructor(options: ThrumApiOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, '');
    this.token = options.token ?? null;
    this.usesCookie = this.token == null && isSameOrigin(this.baseUrl);
    this.timeout = options.timeout ?? 30_000;
    this.fetchImpl = options.fetch ?? ((input, init) => fetch(input, init));
    this.idle = options.idle ?? isIdle;
  }

  // ---- Authentication -------------------------------------------------------

  /** `MfaNeeded` on an account with a second factor; `/auth/mfa` then finishes the sign-in. */
  async login(email: string, password: string): Promise<SignInAnswer> {
    return decodeSignInAnswer(
      await this.object('POST', '/auth/login', { body: { email, password, ...this.cookieAsked() }, auth: false }),
    );
  }

  /** Trades the ticket of `/auth/login` for a session, with a code or a passkey's answer. */
  async answerMfa(ticket: string, proof: { code: string } | { passkey: Json }): Promise<AuthResult> {
    return decodeAuthResult(await this.object('POST', '/auth/mfa', { body: { ticket, ...proof }, auth: false }));
  }

  /** The options for `navigator.credentials.get` that finish this sign-in with a passkey. */
  async passkeyChallenge(ticket: string): Promise<Json> {
    return this.optionsOf(await this.object('POST', '/auth/mfa/passkey', { body: { ticket }, auth: false }));
  }

  async exchange(code: string): Promise<AuthResult> {
    return decodeAuthResult(
      await this.object('POST', '/auth/exchange', { body: { code, ...this.cookieAsked() }, auth: false }),
    );
  }

  async logout(): Promise<void> {
    await this.send('POST', '/auth/logout');
  }

  async me(): Promise<Me> {
    return decodeMe(await this.object('GET', '/me'));
  }

  // ---- Account security --------------------------------------------

  /** Refused with 403 `factor_required` until `code` is sent, on an account with a second factor. */
  async changePassword(currentPassword: string, newPassword: string, code?: string): Promise<void> {
    this.noteRotation(
      await this.send('POST', '/me/password', {
        body: withCode({ current_password: currentPassword, new_password: newPassword }, code),
      }),
    );
  }

  async listSessions(): Promise<AccountSession[]> {
    return this.decodeList(await this.send('GET', '/me/sessions'), decodeAccountSession);
  }

  async endSession(id: string): Promise<void> {
    await this.send('DELETE', `/me/sessions/${seg(id)}`);
  }

  /** Every session but this one ends. */
  async endOtherSessions(): Promise<void> {
    await this.send('DELETE', '/me/sessions');
  }

  /** A terminal's sign-in request by the code it shows; 404 once decided or expired. */
  async deviceRequest(code: string): Promise<DeviceRequest> {
    return decodeDeviceRequest(await this.object('GET', `/auth/device/${seg(code)}`));
  }

  /** Lets the terminal in; refused with 403 `factor_required` as any `Confirm` is. */
  async approveDevice(code: string, confirm: Confirm): Promise<void> {
    await this.send('POST', `/auth/device/${seg(code)}/approve`, { body: confirmJson(confirm) });
  }

  async denyDevice(code: string): Promise<void> {
    await this.send('POST', `/auth/device/${seg(code)}/deny`, { body: {} });
  }

  /** A code for a phone to scan, for ten minutes; 429 while five are open. */
  async createPairing(): Promise<NewPairing> {
    return decodeNewPairing(await this.object('POST', '/me/pairings', { body: {} }));
  }

  /** Whether a phone asked with pairing [id]; 404 once it expired. Its request is approved as a terminal's. */
  async pairing(id: string): Promise<Pairing> {
    return decodePairing(await this.object('GET', `/me/pairings/${seg(id)}`));
  }

  /** An MCP client's request to connect, by its id; 404 once decided or expired. */
  async connectRequest(id: string): Promise<ConnectRequest> {
    return decodeConnectRequest(await this.object('GET', `/auth/oauth/requests/${seg(id)}`));
  }

  /** Lets the client in: where to send the browser, with its code. Refused with 403
   * `factor_required` as any `Confirm` is. */
  async approveConnect(id: string, confirm: Confirm): Promise<string> {
    return decodeConnectRedirect(
      await this.object('POST', `/auth/oauth/requests/${seg(id)}/approve`, { body: confirmJson(confirm) }),
    );
  }

  /** Refuses the client: where to send the browser, to tell it so. */
  async denyConnect(id: string): Promise<string> {
    return decodeConnectRedirect(await this.object('POST', `/auth/oauth/requests/${seg(id)}/deny`, { body: {} }));
  }

  async listAuthEvents(): Promise<AuthEvent[]> {
    return this.decodeList(await this.send('GET', '/me/auth-events'), decodeAuthEvent);
  }

  async mfaStatus(): Promise<MfaStatus> {
    return decodeMfaStatus(await this.object('GET', '/me/mfa'));
  }

  /** A new seed to scan; `confirmTotp` turns it on. */
  async beginTotp(confirm: Confirm): Promise<TotpSetup> {
    return decodeTotpSetup(await this.object('POST', '/me/mfa/totp', { body: confirmJson(confirm) }));
  }

  async confirmTotp(code: string): Promise<TotpConfirmed> {
    const answer = await this.object('POST', '/me/mfa/totp/confirm', { body: { code } });
    this.noteRotation(answer);
    return decodeTotpConfirmed(answer);
  }

  async removeTotp(confirm: Confirm): Promise<void> {
    await this.send('POST', '/me/mfa/totp/remove', { body: confirmJson(confirm) });
  }

  /** Ten new ones, shown once; the old ones stop working. */
  async renewRecoveryCodes(confirm: Confirm): Promise<string[]> {
    const answer = await this.object('POST', '/me/mfa/recovery-codes', { body: confirmJson(confirm) });
    this.noteRotation(answer);
    const codes = answer['recovery_codes'];
    return Array.isArray(codes) ? codes.map(String) : [];
  }

  /** The options for `navigator.credentials.create`. */
  async passkeyOptions(confirm: Confirm): Promise<Json> {
    return this.optionsOf(await this.object('POST', '/me/mfa/passkeys/options', { body: confirmJson(confirm) }));
  }

  /** What the browser created, against the options just issued. */
  async addPasskey(name: string, credential: Json): Promise<PasskeyAdded> {
    const answer = await this.object('POST', '/me/mfa/passkeys', { body: { name, credential } });
    this.noteRotation(answer);
    return decodePasskeyAdded(answer);
  }

  async removePasskey(id: string, confirm: Confirm): Promise<void> {
    await this.send('POST', `/me/mfa/passkeys/${seg(id)}/remove`, { body: confirmJson(confirm) });
  }

  /**
   * Sets the caller's own board choice per epic: `true` puts its members in the
   * board's columns, `false` groups them on its card. 1 to 200 epic keys the caller reads;
   * otherwise 422 listing each bad key, and nothing is stored. It answers the stored values.
   */
  /** Whether the caller flattened the board: every member in its column, no epics lane. */
  async boardFlat(): Promise<boolean> {
    const answer = await this.object('GET', '/me/board');
    return answer['flat'] === true;
  }

  /** Sets whether the caller flattens the board; answers what the board stored. */
  async setBoardFlat(flat: boolean): Promise<boolean> {
    const answer = await this.object('PUT', '/me/board', { body: { flat } });
    return answer['flat'] === true;
  }

  async setEpicBoard(inColumns: Record<string, boolean>): Promise<Record<string, boolean>> {
    const answer = await this.object('PUT', '/me/epic-board', { body: { in_columns: inColumns } });
    const stored = answer['in_columns'];
    const out: Record<string, boolean> = {};
    if (stored != null && typeof stored === 'object' && !Array.isArray(stored)) {
      for (const [k, v] of Object.entries(stored)) if (typeof v === 'boolean') out[k] = v;
    }
    return out;
  }

  // ---- Orgs -----------------------------------------------------------------

  async listOrgs(): Promise<Org[]> {
    return this.decodeList(await this.send('GET', '/orgs'), decodeOrg);
  }

  async getOrg(key: string): Promise<OrgDetail> {
    return decodeOrgDetail(await this.object('GET', `/orgs/${seg(key)}`));
  }

  /** Staff set where the org's jobs labelled `github` start, or with null start none. */
  async setDispatch(key: string, dispatch: Dispatch | null): Promise<Dispatch | null> {
    const body =
      dispatch == null
        ? null
        : { repo: dispatch.repo, workflow: dispatch.workflow, ref: dispatch.ref, token_env: dispatch.tokenEnv };
    const j = await this.send('PUT', `/orgs/${seg(key)}/dispatch`, { body });
    return j == null ? null : decodeDispatch(j as Json);
  }

  /** Staff rename the org; its key (and every item key) stays. */
  async renameOrg(key: string, name: string): Promise<Org> {
    return decodeOrg(await this.object('PATCH', `/orgs/${seg(key)}`, { body: { name } }));
  }

  /** Staff set how long the triage conversation waits for a person; null: the board's default. */
  async setTriageIdle(key: string, seconds: number | null): Promise<Org> {
    return decodeOrg(await this.object('PATCH', `/orgs/${seg(key)}`, { body: { triage_idle_seconds: seconds } }));
  }

  /** Staff set how many days a closed item stays on the board; null: the board's default. */
  async setClosedDays(key: string, days: number | null): Promise<Org> {
    return decodeOrg(await this.object('PATCH', `/orgs/${seg(key)}`, { body: { closed_days: days } }));
  }

  /** Staff only: replaces the org's workflow. */
  async putWorkflow(key: string, workflow: Json): Promise<OrgDetail> {
    return decodeOrgDetail(await this.object('PUT', `/orgs/${seg(key)}/workflow`, { body: workflow }));
  }

  /** Staff read the org's sort file. */
  /** Related items tuning of the org: its setting and latest runs. Staff only. */
  async getRelatedTuning(key: string): Promise<RelatedTuningView> {
    return decodeRelatedTuningView(await this.object('GET', `/orgs/${seg(key)}/related/tuning`));
  }

  /** Staff start a tuning run now; it judges, scores and proposes in the background. */
  async startRelatedTuning(key: string): Promise<void> {
    await this.send('POST', `/orgs/${seg(key)}/related/tune`, { body: {} });
  }

  /** Staff accept or reject what a tuning run proposed. */
  async decideRelatedTuning(key: string, id: string, status: 'accepted' | 'rejected'): Promise<RelatedTuning> {
    return decodeRelatedTuning(
      await this.object('PATCH', `/orgs/${seg(key)}/related/tunings/${seg(id)}`, { body: { status } }),
    );
  }

  /** The org's root context and each project's. Staff only. */
  async getContext(key: string): Promise<ContextView> {
    return decodeContextView(await this.object('GET', `/orgs/${seg(key)}/context`));
  }

  /** Staff save the org's next context version, or a project's; null clears it. */
  async putContext(key: string, project: string | null, body: string | null): Promise<void> {
    const path = project == null ? `/orgs/${seg(key)}/context` : `/orgs/${seg(key)}/projects/${seg(project)}/context`;
    await this.send('PUT', path, { body: { body } });
  }

  /** Staff ask the board to draft a context proposal now; it runs in the background. */
  async proposeContext(key: string): Promise<void> {
    await this.send('POST', `/orgs/${seg(key)}/context/propose`, { body: {} });
  }

  async listContextProposals(key: string): Promise<ContextProposal[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/context/proposals`), decodeContextProposal);
  }

  /** Staff accept (with their edit, when [body] is given) or reject a context proposal. */
  async decideContextProposal(
    key: string,
    id: string,
    decision: { status: 'accepted' | 'rejected'; body?: string; note?: string },
  ): Promise<ContextProposal> {
    return decodeContextProposal(
      await this.object('PATCH', `/orgs/${seg(key)}/context/proposals/${seg(id)}`, { body: decision }),
    );
  }

  /** How embedding stands for the org. Staff only. */
  async getEmbeddings(key: string): Promise<EmbeddingsStatus> {
    return decodeEmbeddingsStatus(await this.object('GET', `/orgs/${seg(key)}/embeddings`));
  }

  async getSort(key: string): Promise<SortSettings> {
    return decodeSortSettings(await this.object('GET', `/orgs/${seg(key)}/sort`));
  }

  /** Staff replace the org's sort file; null removes it, and its items are no longer sorted. */
  async putSort(key: string, file: Json | null): Promise<SortSettings> {
    return decodeSortSettings(await this.object('PUT', `/orgs/${seg(key)}/sort`, { body: file }));
  }

  /** Staff start a tuning run of the org's sort file; it ends in the background. */
  async tuneSort(key: string): Promise<void> {
    await this.send('POST', `/orgs/${seg(key)}/sort/tune`, { body: {} });
  }

  /** The org's proposals of a tuned sort file, newest first. */
  async listSortProposals(key: string): Promise<SortProposal[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/sort/proposals`), decodeSortProposal);
  }

  /** Staff accept (with their edit of the draft, when [file] is given) or reject a proposal. */
  async decideSortProposal(
    key: string,
    id: string,
    accept: boolean,
    opts: { note?: string | null; file?: Json | null } = {},
  ): Promise<SortProposal> {
    return decodeSortProposal(
      await this.object('PATCH', `/orgs/${seg(key)}/sort/proposals/${seg(id)}`, {
        body: {
          status: accept ? 'accepted' : 'rejected',
          ...(opts.note ? { note: opts.note } : {}),
          ...(opts.file ? { file: opts.file } : {}),
        },
      }),
    );
  }

  /** Staff sort [itemKey] now; it answers the run's artifact, null when nothing was asked. */
  async runSort(itemKey: string): Promise<Json | null> {
    const answer = await this.object('POST', `/items/${seg(itemKey)}/sort`, { body: {} });
    const artifact = answer['artifact'];
    return artifact != null && typeof artifact === 'object' && !Array.isArray(artifact) ? (artifact as Json) : null;
  }

  // ---- Board chat -------------------------------------------------

  /** Staff read the org's chat file; null when it has none (the board answers 404). */
  async getChatSettings(key: string): Promise<ChatSettings | null> {
    try {
      return decodeChatSettings(await this.object('GET', `/orgs/${seg(key)}/chat`));
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  }

  /** Staff replace the org's chat file; null removes it, and the org has no chat. */
  async putChatSettings(key: string, file: ChatFile | null): Promise<ChatSettings | null> {
    const json = await this.send('PUT', `/orgs/${seg(key)}/chat`, { body: file });
    if (json == null || typeof json !== 'object' || Array.isArray(json)) return null;
    const view = json as Json;
    return view['file'] != null && typeof view['file'] === 'object' ? decodeChatSettings(view) : null;
  }

  /** The caller's own chats in org [key], newest first; 404 when the org has no chat for them. */
  async listChats(key: string): Promise<ChatList> {
    return decodeChatList(await this.object('GET', `/orgs/${seg(key)}/chats`));
  }

  async createChat(key: string, title?: string | null): Promise<Chat> {
    return decodeChat(await this.object('POST', `/orgs/${seg(key)}/chats`, { body: title ? { title } : {} }));
  }

  async getChat(id: string): Promise<Chat> {
    return decodeChat(await this.object('GET', `/chats/${seg(id)}`));
  }

  async renameChat(id: string, title: string): Promise<Chat> {
    return decodeChat(await this.object('PATCH', `/chats/${seg(id)}`, { body: { title } }));
  }

  /** Deletes the chat with its messages, turns and proposals. */
  async deleteChat(id: string): Promise<void> {
    await this.send('DELETE', `/chats/${seg(id)}`);
  }

  /**
   * The chat's messages after message [after] (all of them when null). With [wait]
   * (seconds, at most 30), the answer waits until something in the chat changes.
   */
  async chatMessages(id: string, after: string | null = null, wait = 0, signal?: AbortSignal): Promise<ChatPage> {
    const json = await this.send('GET', `/chats/${seg(id)}/messages`, {
      query: { after: after ?? undefined, wait: wait > 0 ? Math.min(wait, 30) : undefined },
      signal,
    });
    if (json == null || typeof json !== 'object' || Array.isArray(json)) {
      throw new ApiError(0, 'bad_response', 'The chat came back empty.');
    }
    return decodeChatPage(json as Json);
  }

  /** Writes in the chat and queues the assistant's turn; 409 while a turn runs, 422 past a cap. */
  async sendChatMessage(id: string, body: string): Promise<ChatMessage> {
    return decodeChatMessage(await this.object('POST', `/chats/${seg(id)}/messages`, { body: { body } }));
  }

  /** The owner confirms a proposal: the board runs it now, as them. */
  async confirmChatProposal(id: string, proposalId: string): Promise<ChatProposal> {
    return decodeChatProposal(
      await this.object('POST', `/chats/${seg(id)}/proposals/${seg(proposalId)}/confirm`, { body: {} }),
    );
  }

  async rejectChatProposal(id: string, proposalId: string): Promise<ChatProposal> {
    return decodeChatProposal(
      await this.object('POST', `/chats/${seg(id)}/proposals/${seg(proposalId)}/reject`, { body: {} }),
    );
  }

  // ---- Connections, staff only --------------------------------------

  async listConnections(key: string): Promise<Connection[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/connections`), decodeConnection);
  }

  async getConnection(key: string, name: string): Promise<Connection> {
    return decodeConnection(await this.object('GET', `/orgs/${seg(key)}/connections/${seg(name)}`));
  }

  /** Create or replace a connection; a 422 lists every problem of its body. */
  async putConnection(key: string, name: string, body: ConnectionBody): Promise<Connection> {
    return decodeConnection(
      await this.object('PUT', `/orgs/${seg(key)}/connections/${seg(name)}`, { body: body as unknown as Json }),
    );
  }

  /** 409 while a routine names it. */
  async deleteConnection(key: string, name: string): Promise<void> {
    await this.send('DELETE', `/orgs/${seg(key)}/connections/${seg(name)}`);
  }

  /** Ask it for its tools now; a command's check waits for a runner that may start commands. */
  async checkConnection(key: string, name: string): Promise<Connection> {
    return decodeConnection(await this.object('POST', `/orgs/${seg(key)}/connections/${seg(name)}/check`, { body: {} }));
  }

  // ---- Routines, staff only -----------------------------------------

  async listRoutines(key: string): Promise<Routine[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/routines`), decodeRoutine);
  }

  async getRoutine(key: string, name: string): Promise<RoutineDetail> {
    return decodeRoutineDetail(await this.object('GET', `/orgs/${seg(key)}/routines/${seg(name)}`));
  }

  /** Create or replace a routine; a 422 lists every problem of its body. */
  async putRoutine(key: string, name: string, body: RoutineBody): Promise<Routine> {
    return decodeRoutine(await this.object('PUT', `/orgs/${seg(key)}/routines/${seg(name)}`, { body }));
  }

  async deleteRoutine(key: string, name: string): Promise<void> {
    await this.send('DELETE', `/orgs/${seg(key)}/routines/${seg(name)}`);
  }

  /** Run it now; 409 while its last run goes on or the org's monthly cap is reached. */
  async runRoutine(key: string, name: string): Promise<RoutineRunSummary> {
    return decodeRoutineRunSummary(
      await this.object('POST', `/orgs/${seg(key)}/routines/${seg(name)}/run`, { body: {} }),
    );
  }

  async getRoutineRun(id: string): Promise<RoutineRun> {
    return decodeRoutineRun(await this.object('GET', `/routine-runs/${seg(id)}`));
  }

  /** The org's findings of [status] (all when null), newest first. */
  async listRoutineFindings(key: string, status: string | null): Promise<RoutineFinding[]> {
    return this.decodeList(
      await this.send('GET', `/orgs/${seg(key)}/routine-findings`, { query: { status: status ?? undefined } }),
      decodeRoutineFinding,
    );
  }

  /** File a proposed finding as an internal item, in the caller's name. */
  async fileFinding(
    id: string,
    changes: { project?: string; itemKind?: string; title?: string } = {},
  ): Promise<RoutineFinding> {
    const body: Json = {};
    if (changes.project) body['project'] = changes.project;
    if (changes.itemKind) body['item_kind'] = changes.itemKind;
    if (changes.title) body['title'] = changes.title;
    return decodeRoutineFinding(await this.object('POST', `/routine-findings/${seg(id)}/file`, { body }));
  }

  /** Add a proposed finding to item [item]'s conversation. */
  async attachFinding(id: string, item: string): Promise<RoutineFinding> {
    return decodeRoutineFinding(await this.object('POST', `/routine-findings/${seg(id)}/attach`, { body: { item } }));
  }

  async dismissFinding(id: string): Promise<RoutineFinding> {
    return decodeRoutineFinding(await this.object('POST', `/routine-findings/${seg(id)}/dismiss`, { body: {} }));
  }

  // ---- Review finding outcomes, staff only ----------------------------------

  /** The findings of the item and its parts, newest review first. */
  async reviewFindings(itemKey: string): Promise<ReviewFinding[]> {
    return this.decodeList(await this.send('GET', `/items/${seg(itemKey)}/review-findings`), decodeReviewFinding);
  }

  /** Staff's override: the finding was not a real problem. */
  async markReviewFindingWrong(id: string, reason?: string): Promise<ReviewFinding> {
    const body: Json = {};
    if (reason) body['reason'] = reason;
    return decodeReviewFinding(await this.object('POST', `/review-findings/${seg(id)}/wrong`, { body }));
  }

  async restoreReviewFinding(id: string): Promise<ReviewFinding> {
    return decodeReviewFinding(await this.object('POST', `/review-findings/${seg(id)}/restore`, { body: {} }));
  }

  // ---- Feature map, staff only ---------------------------------

  async getFeatureMap(key: string, project: string): Promise<FeatureMap> {
    return decodeFeatureMap(await this.object('GET', mapPath(key, project)));
  }

  /**
   * Creates entry [entry] (it needs a title) or changes it. Each field sent whose value changes
   * becomes staff's and drops its proposal; a field left out stays. A 422 lists every problem.
   */
  async putMapEntry(key: string, project: string, entry: string, edit: EntryEdit): Promise<MapEntry> {
    return decodeMapEntry(await this.object('PUT', entryPath(key, project, entry), { body: edit }));
  }

  /** Its last content stays in its `deleted` change; a run that reaches it again adds it anew. */
  async deleteMapEntry(key: string, project: string, entry: string): Promise<void> {
    await this.send('DELETE', entryPath(key, project, entry));
  }

  /** Staff mark an entry seen or stale, a stale one with why; a later run may change it again. */
  async markMapEntry(
    key: string,
    project: string,
    entry: string,
    status: 'seen' | 'stale',
    reason?: string | null,
  ): Promise<MapEntry> {
    return decodeMapEntry(
      await this.object('POST', `${entryPath(key, project, entry)}/mark`, {
        body: { status, ...(status === 'stale' && reason ? { reason } : {}) },
      }),
    );
  }

  /** The run's value of [field] replaces staff's, and the field is the runs' to keep current again. */
  async acceptMapProposal(key: string, project: string, entry: string, field: string): Promise<MapEntry> {
    return decodeMapEntry(
      await this.object('POST', `${entryPath(key, project, entry)}/proposals/${seg(field)}/accept`, { body: {} }),
    );
  }

  /** Staff's value of [field] stays, still theirs. */
  async dismissMapProposal(key: string, project: string, entry: string, field: string): Promise<MapEntry> {
    return decodeMapEntry(
      await this.object('POST', `${entryPath(key, project, entry)}/proposals/${seg(field)}/dismiss`, { body: {} }),
    );
  }

  /** The entry's picture, with its media type; 404 when it has none. */
  downloadMapScreenshot(key: string, project: string, entry: string): Promise<FileDownload> {
    return this.download(`${entryPath(key, project, entry)}/screenshot`);
  }

  /** The map's changes, newest first (at most 100); only [entry]'s, or only flow [flow]'s, when given. */
  async listMapChanges(key: string, project: string, entry?: string | null, flow?: string | null): Promise<MapChange[]> {
    return this.decodeList(
      await this.send('GET', `${mapPath(key, project)}/changes`, {
        query: { entry: entry ?? undefined, flow: flow ?? undefined },
      }),
      decodeMapChange,
    );
  }

  /**
   * Creates flow [flow] (it needs a title and its steps) or changes it. Each field sent whose
   * value changes becomes staff's and drops its proposal. A 422 lists every problem.
   */
  async putMapFlow(key: string, project: string, flow: string, edit: FlowEdit): Promise<MapFlow> {
    return decodeMapFlow(await this.object('PUT', flowPath(key, project, flow), { body: edit }));
  }

  /** Its last content stays in its `deleted` change. */
  async deleteMapFlow(key: string, project: string, flow: string): Promise<void> {
    await this.send('DELETE', flowPath(key, project, flow));
  }

  /** What the run walked replaces staff's [field] of the flow, which is the runs' again. */
  async acceptFlowProposal(key: string, project: string, flow: string, field: string): Promise<MapFlow> {
    return decodeMapFlow(
      await this.object('POST', `${flowPath(key, project, flow)}/proposals/${seg(field)}/accept`, { body: {} }),
    );
  }

  /** Staff's [field] of the flow stays, still theirs. */
  async dismissFlowProposal(key: string, project: string, flow: string, field: string): Promise<MapFlow> {
    return decodeMapFlow(
      await this.object('POST', `${flowPath(key, project, flow)}/proposals/${seg(field)}/dismiss`, { body: {} }),
    );
  }

  /** Staff replace the survey's settings, sent whole; a 422 lists every problem. */
  async putSurveySettings(key: string, project: string, settings: SurveySettings): Promise<Survey> {
    return decodeSurvey(await this.object('PUT', `${mapPath(key, project)}/survey`, { body: settings }));
  }

  /**
   * Queues a survey now. 409 while the project's last one is queued or running, or the org's
   * monthly cap is reached; 422 when no connection is granted to verify.
   */
  async startSurvey(key: string, project: string): Promise<SurveyRun> {
    return decodeSurveyRun(await this.object('POST', `${mapPath(key, project)}/surveys`, { body: {} }));
  }

  /** The project's surveys without their reports, newest first (at most 30). */
  async listSurveys(key: string, project: string): Promise<SurveyRun[]> {
    return this.decodeList(await this.send('GET', `${mapPath(key, project)}/surveys`), decodeSurveyRun);
  }

  /** One survey with its report. */
  async getSurvey(id: string): Promise<SurveyRun> {
    return decodeSurveyRun(await this.object('GET', `/feature-surveys/${seg(id)}`));
  }

  // ---- Features, upkeep, staff only ------------------------------

  /** The project's features as the board last read them; it reads again first when stale. */
  async getFeatures(key: string, project: string): Promise<Features> {
    return decodeFeatures(await this.object('GET', `${mapPath(key, project)}/features`));
  }

  /** One feature with its text, results and notes; [repository] when two define [id]. */
  async getFeature(key: string, project: string, id: string, repository?: string | null): Promise<Feature> {
    return decodeFeature(
      await this.object('GET', `${mapPath(key, project)}/features/${seg(id)}`, {
        query: { repository: repository ?? undefined },
      }),
    );
  }

  /** Reads every repository's features now; the features as they then stand. */
  async refreshFeatures(key: string, project: string): Promise<Features> {
    const json = await this.object('POST', `${mapPath(key, project)}/features/refresh`, { body: {} });
    return decodeFeatures((json['features'] as Json | undefined) ?? json);
  }

  /** What an item's spec named, what its verify runs proved, and what its verify waits for. */
  async getItemFeatures(itemKey: string): Promise<ItemFeatures> {
    return decodeItemFeatures(await this.object('GET', `/items/${seg(itemKey)}/features`));
  }

  /** Staff replace the upkeep's settings, sent whole; a 422 lists every problem. */
  async putUpkeepSettings(key: string, project: string, settings: SurveySettings): Promise<Upkeep> {
    return decodeUpkeep(await this.object('PUT', `${mapPath(key, project)}/upkeep`, { body: settings }));
  }

  /** Queues an upkeep now; 409 while one is queued or running or the cap is reached. */
  async startUpkeep(key: string, project: string): Promise<UpkeepRun> {
    return decodeUpkeepRun(await this.object('POST', `${mapPath(key, project)}/upkeeps`, { body: {} }));
  }

  /** The project's upkeeps without their reports, newest first. */
  async listUpkeeps(key: string, project: string): Promise<UpkeepRun[]> {
    return this.decodeList(await this.send('GET', `${mapPath(key, project)}/upkeeps`), decodeUpkeepRun);
  }

  /** One upkeep with its report. */
  async getUpkeep(id: string): Promise<UpkeepRun> {
    return decodeUpkeepRun(await this.object('GET', `/feature-upkeeps/${seg(id)}`));
  }

  /** The standard workflow an org starts from. */
  async standardWorkflow(): Promise<Json> {
    return this.object('GET', '/workflows/standard');
  }

  /**
   * The org's change count: at once when [seen] is older (or absent), otherwise
   * when the next change arrives or [wait] seconds pass.
   */
  async orgChanges(key: string, seen?: number | null, wait = 0, signal?: AbortSignal): Promise<number> {
    const json = await this.send('GET', `/orgs/${seg(key)}/changes`, {
      query: { seen: seen ?? undefined, wait: wait > 0 ? wait : undefined },
      signal,
    });
    const version = (json as Json | null)?.['version'];
    if (typeof version !== 'number') {
      throw new ApiError(0, 'bad_response', 'The board sent no change count.');
    }
    return Math.trunc(version);
  }

  /** A member uploads a file (a screenshot) to the org; a message or a new item then names it. */
  async upload(key: string, name: string, mediaType: string, bytes: Blob): Promise<FileRef> {
    const response = await this.round(
      this.url(`/orgs/${seg(key)}/files`, { name, media_type: mediaType }),
      {
        method: 'POST',
        headers: {
          ...this.authHeaders(),
          Accept: 'application/json',
          'Content-Type': 'application/octet-stream',
        },
        body: bytes,
      },
    );
    if (!response.ok) throw await errorOf(response);
    return decodeFileRef((await response.json()) as Json);
  }

  /** Admins only. The answer carries the org's secrets, shown once. */
  async createOrg(key: string, name: string, monthlyCapUsdMicros = 0): Promise<OrgCreated> {
    return decodeOrgCreated(
      await this.object('POST', '/orgs', {
        body: { key, name, monthly_cap_usd_micros: monthlyCapUsdMicros },
      }),
    );
  }

  async listSpaces(key: string): Promise<Space[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/spaces`), decodeSpace);
  }

  async createSpace(key: string, name: string, externalId?: string | null): Promise<Space> {
    return decodeSpace(
      await this.object('POST', `/orgs/${seg(key)}/spaces`, {
        body: { name, ...(externalId ? { external_id: externalId } : {}) },
      }),
    );
  }

  /** The caller's saved views of the board in [key]: for staff the shared ones first. */
  async listViews(key: string): Promise<SavedView[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/views`), decodeSavedView);
  }

  /** Saves a view at the end of its strip; [shared] is staff's. 409 when its name is taken. */
  async createView(key: string, view: { name: string; filter: Record<string, string>; shared?: boolean }): Promise<SavedView> {
    return decodeSavedView(
      await this.object('POST', `/orgs/${seg(key)}/views`, {
        body: { name: view.name, filter: view.filter, ...(view.shared ? { shared: true } : {}) },
      }),
    );
  }

  /** Renames, refilters, shares (staff) or moves a view; a field left out stays. */
  async updateView(
    key: string,
    id: string,
    patch: { name?: string; filter?: Record<string, string>; shared?: boolean; position?: number },
  ): Promise<SavedView> {
    return decodeSavedView(await this.object('PATCH', `/orgs/${seg(key)}/views/${seg(id)}`, { body: patch }));
  }

  async deleteView(key: string, id: string): Promise<void> {
    await this.send('DELETE', `/orgs/${seg(key)}/views/${seg(id)}`);
  }

  /** Removes a space; its items become internal. 409 while a member belongs to it. */
  async deleteSpace(key: string, spaceId: string): Promise<void> {
    await this.send('DELETE', `/orgs/${seg(key)}/spaces/${seg(spaceId)}`);
  }

  /** The org's projects (products), by name, each with its repositories. */
  async listProjects(key: string): Promise<Project[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/projects`), decodeProject);
  }

  /** Staff add a project; [slug] is lowercase kebab-case, at most 40 characters. */
  async createProject(key: string, slug: string, name: string): Promise<Project> {
    return decodeProject(await this.object('POST', `/orgs/${seg(key)}/projects`, { body: { slug, name } }));
  }

  /** A new name and, with [newSlug], a new slug. */
  async renameProject(key: string, slug: string, name: string, newSlug?: string | null): Promise<Project> {
    return decodeProject(
      await this.object('PATCH', `/orgs/${seg(key)}/projects/${seg(slug)}`, {
        body: { name, ...(newSlug != null && newSlug !== slug ? { slug: newSlug } : {}) },
      }),
    );
  }

  /**
   * Staff switch a project's settings, as `thrumctl project set` does: only the ones given are
   * sent, the others keep their value. 422 when none is.
   */
  async setProjectSettings(key: string, slug: string, settings: ProjectSettings): Promise<Project> {
    const body: Json = {};
    for (const s of projectSwitches) {
      const value = settings[s.field];
      if (value != null) body[s.wire] = value;
    }
    return decodeProject(await this.object('PATCH', `/orgs/${seg(key)}/projects/${seg(slug)}`, { body }));
  }

  /**
   * Sets one repository's doctor, or removes it with null; the others stay. A 422 lists
   * every problem.
   */
  async setProjectDoctor(key: string, slug: string, repository: string, setting: DoctorSetting | null): Promise<Project> {
    const sent = setting
      ? { url: setting.url, pointer: setting.pointer, ...(setting.label ? { label: setting.label } : {}) }
      : null;
    return decodeProject(
      await this.object('PATCH', `/orgs/${seg(key)}/projects/${seg(slug)}`, { body: { doctor: { [repository]: sent } } }),
    );
  }

  /** Removes an empty project. 409 while it holds items or repositories, or when it is the last. */
  async deleteProject(key: string, slug: string): Promise<void> {
    await this.send('DELETE', `/orgs/${seg(key)}/projects/${seg(slug)}`);
  }

  /** Moves a repository to [project] (a slug) of the same org. */
  async moveRepository(key: string, repositoryId: string, project: string): Promise<Repository> {
    return decodeRepository(
      await this.object('PATCH', `/orgs/${seg(key)}/repositories/${seg(repositoryId)}`, {
        body: { project },
      }),
    );
  }

  async listMembers(key: string): Promise<Member[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/members`), decodeMember);
  }

  /** They leave the org: every session of theirs ends and any job they hold is queued again. */
  async removeMember(key: string, userId: string): Promise<void> {
    await this.send('DELETE', `/orgs/${seg(key)}/members/${seg(userId)}`);
  }

  async addMember(
    key: string,
    member: { email: string; name?: string | null; password?: string | null; role: string; spaceId?: string | null },
  ): Promise<Member> {
    return decodeMember(
      await this.object('POST', `/orgs/${seg(key)}/members`, {
        body: {
          email: member.email,
          ...(member.name != null ? { name: member.name } : {}),
          ...(member.password != null ? { password: member.password } : {}),
          role: member.role,
          ...(member.spaceId != null ? { space_id: member.spaceId } : {}),
        },
      }),
    );
  }

  /** A member's chat limits, staff only; 404 when the org has no chat file. */
  async memberChatLimits(key: string, userId: string): Promise<MemberChatLimits> {
    return decodeMemberChatLimits(await this.object('GET', `/orgs/${seg(key)}/members/${seg(userId)}/chat-limits`));
  }

  /** Sets a member's three chat limits at once: null is the org's default, 0 no limit. */
  async setMemberChatLimits(
    key: string,
    userId: string,
    limits: { maxMessagesPerChat: number | null; maxUsdMicrosPerChat: number | null; dailyUsdMicros: number | null },
  ): Promise<MemberChatLimits> {
    return decodeMemberChatLimits(
      await this.object('PUT', `/orgs/${seg(key)}/members/${seg(userId)}/chat-limits`, {
        body: {
          max_messages_per_chat: limits.maxMessagesPerChat,
          max_usd_micros_per_chat: limits.maxUsdMicrosPerChat,
          daily_usd_micros: limits.dailyUsdMicros,
        },
      }),
    );
  }

  async listRepositories(key: string, project: string): Promise<Repository[]> {
    return this.decodeList(
      await this.send('GET', `/orgs/${seg(key)}/projects/${seg(project)}/repositories`),
      decodeRepository,
    );
  }

  /** Adds a repository to [project] (a slug); its name is unique in the org. */
  async addRepository(
    key: string,
    project: string,
    repository: { name: string; url: string; githubFullName?: string | null },
  ): Promise<Repository> {
    return decodeRepository(
      await this.object('POST', `/orgs/${seg(key)}/projects/${seg(project)}/repositories`, {
        body: {
          name: repository.name,
          url: repository.url,
          ...(repository.githubFullName != null ? { github_full_name: repository.githubFullName } : {}),
        },
      }),
    );
  }

  async listRunners(key: string): Promise<Runner[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/runners`), decodeRunner);
  }

  async createRunner(key: string, name: string, kind: string, labels: string[]): Promise<RunnerCreated> {
    return decodeRunnerCreated(
      await this.object('POST', `/orgs/${seg(key)}/runners`, { body: { name, kind, labels } }),
    );
  }

  async setRunnerPaused(key: string, runnerId: string, paused: boolean): Promise<Runner> {
    return decodeRunner(
      await this.object('PATCH', `/orgs/${seg(key)}/runners/${seg(runnerId)}`, { body: { paused } }),
    );
  }

  /** A new token for the runner, shown once; the old one stops working. */
  async rotateRunnerToken(key: string, runnerId: string): Promise<RunnerCreated> {
    return decodeRunnerCreated(
      await this.object('POST', `/orgs/${seg(key)}/runners/${seg(runnerId)}/token`, { body: {} }),
    );
  }

  /** Removes the runner; a job it holds goes back to the queue. */
  async deleteRunner(key: string, runnerId: string): Promise<void> {
    await this.send('DELETE', `/orgs/${seg(key)}/runners/${seg(runnerId)}`);
  }

  /**
   * Staff only: the runners that cannot work, with what fixes each, and the queued
   * jobs no runner may take now. 403 for reporters and testers.
   */
  async getAttention(key: string): Promise<Attention> {
    return decodeAttention(await this.object('GET', `/orgs/${seg(key)}/attention`));
  }

  // ---- Secrets -----------------------------------------------------

  /** Names and scope only; 409 when the board has no `THRUM_SECRETS_KEY`. */
  async listSecrets(key: string): Promise<OrgSecret[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/secrets`), decodeOrgSecret);
  }

  /** Set or rotate a secret (with `value`), or change who receives it (without). */
  async putSecret(
    key: string,
    name: string,
    secret: { project: string | null; stations: string[]; sessions: boolean; connections: boolean; value?: string },
  ): Promise<OrgSecret> {
    return decodeOrgSecret(
      await this.object('PUT', `/orgs/${seg(key)}/secrets/${seg(name)}`, {
        query: { project: secret.project ?? undefined },
        body: {
          stations: secret.stations,
          sessions: secret.sessions,
          connections: secret.connections,
          ...(secret.value !== undefined ? { value: secret.value } : {}),
        },
      }),
    );
  }

  async deleteSecret(key: string, name: string, project: string | null): Promise<void> {
    await this.send('DELETE', `/orgs/${seg(key)}/secrets/${seg(name)}`, {
      query: { project: project ?? undefined },
    });
  }

  /** The org's audit events, newest first. */
  async listOrgEvents(key: string, kind?: string): Promise<OrgEvent[]> {
    return this.decodeList(
      await this.send('GET', `/orgs/${seg(key)}/events`, { query: { kind } }),
      decodeOrgEvent,
    );
  }

  /** A new webhook or handoff secret, shown this once. */
  async rotateOrgSecret(key: string, which: HmacSecret): Promise<string> {
    const j = await this.object('POST', `/orgs/${seg(key)}/${which}-secret/rotate`, { body: {} });
    return String(j[`${which}_secret`] ?? '');
  }

  /** The webhook or handoff secret of an org made by an earlier version, once; 409 after. */
  async revealOrgSecret(key: string, which: HmacSecret): Promise<string> {
    const j = await this.object('POST', `/orgs/${seg(key)}/${which}-secret/reveal`, { body: {} });
    return String(j[`${which}_secret`] ?? '');
  }

  /** Seal every secret again under the board's current key, after a key rotation. */
  async rekeySecrets(key: string): Promise<Rekeyed> {
    return decodeRekeyed(await this.object('POST', `/orgs/${seg(key)}/secrets/rekey`, { body: {} }));
  }

  // ---- GitHub ------------------------------------------------------

  /** The board's GitHub App, the org's installations, and how each repository is read. */
  async getGitHub(key: string): Promise<GitHubView> {
    return decodeGitHubView(await this.object('GET', `/orgs/${seg(key)}/github`));
  }

  /** The app's install page on GitHub, signed for this org and caller; 409 when the board has no app. */
  async connectGitHub(key: string): Promise<GitHubConnect> {
    return decodeGitHubConnect(await this.object('POST', `/orgs/${seg(key)}/github/connect`, { body: {} }));
  }

  /** Reads the repositories' pull requests and commits from GitHub now; 409 when none can be read. */
  async syncHistory(key: string): Promise<HistorySynced> {
    return decodeHistorySynced(await this.object('POST', `/orgs/${seg(key)}/history/sync`, { body: {} }));
  }

  /** The board forgets the installation; it stays installed on GitHub until uninstalled there. */
  async disconnectGitHub(key: string, installationId: number): Promise<GitHubDisconnected> {
    return decodeGitHubDisconnected(
      await this.object('DELETE', `/orgs/${seg(key)}/github/installations/${installationId}`),
    );
  }

  // ---- Items ----------------------------------------------------------------

  /**
   * The org's items, of one [project] (a slug) when given. [epic]: an
   * epic's key lists its members; `none` the items that are no epic, in none, and no part.
   */
  async listItems(
    key: string,
    filter: {
      state?: string | null;
      spaceId?: string | null;
      project?: string | null;
      epic?: string | null;
      /** Comma-separated: items holding every one. Staff only. */
      label?: string | null;
      /** Comma-separated: items at any one. Staff only. */
      priority?: string | null;
      /** Comma-separated: items of any one. */
      kind?: string | null;
      /** Words every item holds in its key, title or body. */
      q?: string | null;
      /** `priority`, `newest`, `oldest`, `updated` or `key`. */
      sort?: string | null;
    } = {},
  ): Promise<ItemSummary[]> {
    return this.decodeList(
      await this.send('GET', `/orgs/${seg(key)}/items`, {
        query: {
          state: filter.state,
          space_id: filter.spaceId,
          project: filter.project,
          epic: filter.epic,
          label: filter.label,
          priority: filter.priority,
          kind: filter.kind,
          q: filter.q,
          sort: filter.sort,
        },
      }),
      decodeItemSummary,
    );
  }

  /** [project] is required unless the org has exactly one; staff leave [spaceId] out for an internal item. */
  async createItem(
    key: string,
    item: {
      title: string;
      body: string;
      kind: string;
      project?: string | null;
      spaceId?: string | null;
      context?: Record<string, string>;
      files?: FileRef[];
    },
  ): Promise<Item> {
    const files = item.files ?? [];
    return decodeItem(
      await this.object('POST', `/orgs/${seg(key)}/items`, {
        body: {
          title: item.title,
          body: item.body,
          kind: item.kind,
          ...(item.project != null ? { project: item.project } : {}),
          ...(item.spaceId != null ? { space_id: item.spaceId } : {}),
          ...(item.context && Object.keys(item.context).length > 0 ? { context: item.context } : {}),
          ...(files.length > 0 ? { files: files.map(fileRefJson) } : {}),
        },
      }),
    );
  }

  /** Report a problem with a shipped or released item: a new bug that follows it up. */
  async followUp(itemKey: string, report: { title: string; body: string; files?: FileRef[] }): Promise<Item> {
    const files = report.files ?? [];
    return decodeItem(
      await this.object('POST', `/items/${seg(itemKey)}/follow-ups`, {
        body: {
          title: report.title,
          body: report.body,
          ...(files.length > 0 ? { files: files.map(fileRefJson) } : {}),
        },
      }),
    );
  }

  async getItem(itemKey: string): Promise<Item> {
    return decodeItem(await this.object('GET', `/items/${seg(itemKey)}`));
  }

  /** Staff split [itemKey] (in Build) into [parts] by hand, or add them to its parts. */
  async splitItem(itemKey: string, parts: SplitPart[]): Promise<Item> {
    const body = {
      parts: parts.map((p) => ({
        title: p.title,
        repository: p.repository,
        tasks: p.tasks,
        after: p.after,
        ...(p.pullRequest ? { pull_request: p.pullRequest } : {}),
      })),
    };
    return decodeItem(await this.object('POST', `/items/${seg(itemKey)}/parts`, { body }));
  }
  /** Staff move an item, with its parts, to [project] (a slug). */
  async moveItem(itemKey: string, project: string): Promise<Item> {
    return decodeItem(await this.object('PATCH', `/items/${seg(itemKey)}`, { body: { project } }));
  }

  /** [reason] is required when the move asks for one: closing as won't do, failing a test, going back. */
  async move(itemKey: string, to: string, reason?: string | null): Promise<Item> {
    return decodeItem(
      await this.object('POST', `/items/${seg(itemKey)}/moves`, {
        body: { to, ...(reason != null ? { reason } : {}) },
      }),
    );
  }

  /** Staff skip a [station] that holds the item: the column's next station starts. */
  async skip(itemKey: string, station: string, reason: string): Promise<Item> {
    return decodeItem(await this.object('POST', `/items/${seg(itemKey)}/skip`, { body: { station, reason } }));
  }

  /**
   * The conversation after message [after]. With [wait] (seconds), the answer
   * waits until something about the item changes.
   */
  async messages(itemKey: string, after = 0, wait = 0, signal?: AbortSignal): Promise<MessagePage> {
    const json = await this.send('GET', `/items/${seg(itemKey)}/messages`, {
      query: { after, wait: wait > 0 ? wait : undefined },
      signal,
    });
    if (json == null || typeof json !== 'object' || Array.isArray(json)) {
      throw new ApiError(0, 'bad_response', 'The conversation came back empty.');
    }
    return decodeMessagePage(json as Json);
  }

  async say(itemKey: string, body: string, files: FileRef[] = []): Promise<Message> {
    return decodeMessage(
      await this.object('POST', `/items/${seg(itemKey)}/messages`, {
        body: { body, ...(files.length > 0 ? { files: files.map(fileRefJson) } : {}) },
      }),
    );
  }

  /** The [n]th file of conversation message [messageId]. */
  downloadMessageFile(itemKey: string, messageId: number, n: number): Promise<FileDownload> {
    return this.download(`/items/${seg(itemKey)}/messages/${messageId}/files/${n}`);
  }

  /** Staff only: runs [station] again where the item stands (*send back*). */
  async rerun(itemKey: string, station: string, feedback?: string | null): Promise<Item> {
    return decodeItem(
      await this.object('POST', `/items/${seg(itemKey)}/rerun`, {
        body: { station, ...(feedback != null ? { feedback } : {}) },
      }),
    );
  }

  async putContract(itemKey: string, contract: Contract): Promise<Item> {
    return decodeItem(await this.object('PUT', `/items/${seg(itemKey)}/contract`, { body: contract }));
  }

  /** Staff make [itemKey]'s build wait until [blocker] gets to [until]. */
  async block(itemKey: string, blocker: string, until: string): Promise<Item> {
    return decodeItem(await this.object('POST', `/items/${seg(itemKey)}/blockers`, { body: { blocker, until } }));
  }

  /**
   * Staff choose the model and effort of [station]'s next runs on [itemKey], not
   * capped by its step. An undefined half stays as it is; `{to: null}`
   * clears it.
   */
  async setThinking(itemKey: string, station: string, model?: Change<string>, effort?: Change<string>): Promise<Item> {
    return decodeItem(
      await this.object('PUT', `/items/${seg(itemKey)}/thinking`, {
        body: {
          station,
          ...(model !== undefined ? { model: model.to } : {}),
          ...(effort !== undefined ? { effort: effort.to } : {}),
        },
      }),
    );
  }

  /**
   * Staff put [itemKey] in [epic]; it answers the member. Moving it out of
   * another epic is the same request, with the [reason] it leaves that one.
   */
  async setEpic(itemKey: string, epic: string, reason?: string | null): Promise<Item> {
    return decodeItem(
      await this.object('PUT', `/items/${seg(itemKey)}/epic`, {
        body: { epic, ...(reason != null ? { reason } : {}) },
      }),
    );
  }

  /**
   * Staff move [itemKey] to space [spaceId], or make it internal with null; its
   * parts follow it. Refused (422, every reason listed) for a part, or across an epic's space.
   */
  /** Staff set how soon [itemKey] is worked on; it answers the item. */
  async setPriority(itemKey: string, priority: string, reason?: string | null): Promise<Item> {
    return decodeItem(
      await this.object('PUT', `/items/${seg(itemKey)}/priority`, {
        body: { priority, ...(reason != null ? { reason } : {}) },
      }),
    );
  }

  /**
   * Staff rule [itemKey] a duplicate of [of], as a triage's ruling does: open or
   * closed as won't do, it closes with the link; closed as done, it follows [of] up as a
   * possible regression. Refused (422, every rule listed) for an epic, a part, a closed item.
   */
  async markDuplicate(itemKey: string, of: string): Promise<Item> {
    return decodeItem(await this.object('PUT', `/items/${seg(itemKey)}/duplicate-of`, { body: { of } }));
  }

  /** Staff add and remove [itemKey]'s labels in one change; it answers the item. */
  async changeLabels(itemKey: string, add: string[], remove: string[]): Promise<Item> {
    return decodeItem(await this.object('POST', `/items/${seg(itemKey)}/labels`, { body: { add, remove } }));
  }

  async setSpace(itemKey: string, spaceId: string | null, reason?: string | null): Promise<Item> {
    return decodeItem(
      await this.object('PUT', `/items/${seg(itemKey)}/space`, {
        body: { space_id: spaceId, ...(reason != null ? { reason } : {}) },
      }),
    );
  }

  /** Staff take [itemKey] out of its epic, saying why; it answers the member. */
  async removeFromEpic(itemKey: string, reason: string): Promise<Item> {
    return decodeItem(await this.object('DELETE', `/items/${seg(itemKey)}/epic`, { body: { reason } }));
  }

  /** Staff drop the link that holds [itemKey] for [blocker], with the reason it no longer holds. */
  async unblock(itemKey: string, blocker: string, reason: string): Promise<Item> {
    return decodeItem(await this.object('POST', `/items/${seg(itemKey)}/unblock`, { body: { blocker, reason } }));
  }

  /** How the board is doing over the last [days] (staff), for one space and one project when given. */
  async insights(
    key: string,
    filter: { days?: number; spaceId?: string | null; project?: string | null } = {},
  ): Promise<Insights> {
    const json = await this.send('GET', `/orgs/${seg(key)}/insights`, {
      query: { days: filter.days ?? 30, space_id: filter.spaceId, project: filter.project },
    });
    if (json == null || typeof json !== 'object' || Array.isArray(json)) {
      throw new ApiError(0, 'bad_response', 'The insights were not JSON.');
    }
    return decodeInsights(json as Json);
  }

  // ---- Stations and lessons, staff only ---------------------------

  async listStations(key: string): Promise<StationView[]> {
    return this.decodeList(await this.send('GET', `/orgs/${seg(key)}/stations`), decodeStationView);
  }

  async getStation(key: string, station: string): Promise<StationDetail> {
    return decodeStationDetail(await this.object('GET', `/orgs/${seg(key)}/stations/${seg(station)}`));
  }

  /** Saves a new version of [station]'s definition; a null [body] returns to the built-in one. */
  async putStation(key: string, station: string, body: string | null): Promise<StationDetail> {
    return decodeStationDetail(
      await this.object('PUT', `/orgs/${seg(key)}/stations/${seg(station)}`, { body: { body } }),
    );
  }

  /** The org's lessons, newest first; of one [station] or [status] when given. */
  async listLessons(key: string, filter: { station?: string; status?: string } = {}): Promise<Lesson[]> {
    return this.decodeList(
      await this.send('GET', `/orgs/${seg(key)}/lessons`, { query: filter }),
      decodeLesson,
    );
  }

  /** Staff write a lesson themselves; the station follows it from its next run. */
  async addLesson(key: string, station: string, text: string): Promise<Lesson> {
    return decodeLesson(await this.object('POST', `/orgs/${seg(key)}/lessons`, { body: { station, text } }));
  }

  /** Accept (`active`, with staff's own [text] when they edited it), reject or retire a lesson. */
  async decideLesson(key: string, id: string, status: string, text?: string | null): Promise<Lesson> {
    return decodeLesson(
      await this.object('PATCH', `/orgs/${seg(key)}/lessons/${seg(id)}`, {
        body: { status, ...(text != null ? { text } : {}) },
      }),
    );
  }

  // ---- Decisions, staff only ---------------------------------------

  /** The org's decisions of one [status] (`open` by default), newest first, with their item. */
  async listDecisions(key: string, status = 'open'): Promise<OrgDecision[]> {
    return this.decodeList(
      await this.send('GET', `/orgs/${seg(key)}/decisions`, { query: { status } }),
      decodeOrgDecision,
    );
  }

  /**
   * Answers decision [id] of [itemKey] with exactly one of `choice` and `other`;
   * a blank note and `lesson: false` are left out. Answers the item.
   */
  async answerDecision(itemKey: string, id: string, reply: DecisionReply): Promise<Item> {
    const note = reply.note?.trim();
    return decodeItem(
      await this.object('POST', `/items/${seg(itemKey)}/decisions/${seg(id)}/answer`, {
        body: {
          ...(reply.choice != null ? { choice: reply.choice } : {}),
          ...(reply.other != null ? { other: reply.other } : {}),
          ...(note ? { note } : {}),
          ...(reply.lesson ? { lesson: true } : {}),
        },
      }),
    );
  }

  // ---- Artifacts --------------------------------------------------------------

  async getArtifact(id: string): Promise<Artifact> {
    return decodeArtifact(await this.object('GET', `/artifacts/${seg(id)}`));
  }

  downloadArtifactFile(id: string, name: string): Promise<FileDownload> {
    return this.download(`/artifacts/${seg(id)}/files/${seg(name)}`);
  }

  // ---- Plumbing -------------------------------------------------------------

  /** The absolute (or origin-relative) URL of an API path such as `/items/AC-1`. */
  url(path: string, query?: Query): string {
    const params = new URLSearchParams();
    for (const [k, v] of Object.entries(query ?? {})) {
      if (v != null) params.set(k, String(v));
    }
    const qs = params.toString();
    return `${this.baseUrl}/api/v1${path}${qs ? `?${qs}` : ''}`;
  }

  private authHeaders(): Record<string, string> {
    return this.token ? { Authorization: `Bearer ${this.token}` } : {};
  }

  private noteRotation(answer: unknown): void {
    const token = (answer as Json | null)?.['token'];
    if (this.token != null && typeof token === 'string') this.rotatedToken = token;
  }

  private cookieAsked(): Json {
    return this.usesCookie ? { cookie: true } : {};
  }

  private optionsOf(answer: Json): Json {
    const options = answer['options'];
    if (options != null && typeof options === 'object' && !Array.isArray(options)) return options as Json;
    throw new ApiError(0, 'bad_response', 'The board sent no passkey options.');
  }

  private async download(path: string): Promise<FileDownload> {
    const response = await this.round(this.url(path), { headers: this.authHeaders() });
    if (!response.ok) throw await errorOf(response);
    const blob = await response.blob();
    return { blob, mediaType: response.headers.get('content-type') ?? 'application/octet-stream' };
  }

  private async object(method: string, path: string, options: Send = {}): Promise<Json> {
    const json = await this.send(method, path, options);
    if (json != null && typeof json === 'object' && !Array.isArray(json)) return json as Json;
    throw new ApiError(
      0,
      'bad_response',
      `The server sent no JSON object for ${method} ${path}. Check the server address.`,
    );
  }

  private decodeList<T>(json: unknown, decode: (j: Json) => T): T[] {
    try {
      return decodeList(json, decode);
    } catch (e) {
      if (e instanceof FormatError) {
        throw new ApiError(0, 'bad_response', `The server sent a list the app cannot read: ${e.message}`);
      }
      throw e;
    }
  }

  private async send(method: string, path: string, options: Send = {}): Promise<unknown> {
    const headers: Record<string, string> = { Accept: 'application/json' };
    if (options.auth !== false) Object.assign(headers, this.authHeaders());
    let body: string | undefined;
    if (options.body !== undefined) {
      headers['Content-Type'] = 'application/json';
      body = JSON.stringify(options.body);
    }
    const response = await this.round(this.url(path, options.query), {
      method,
      headers,
      body,
      signal: options.signal,
    });
    if (!response.ok) throw await errorOf(response);
    const text = await response.text();
    if (response.status === 204 || text.length === 0) return null;
    try {
      return JSON.parse(text);
    } catch {
      throw new ApiError(
        response.status,
        'bad_response',
        `The server did not answer with JSON for ${method} ${path}. Check the server address.`,
      );
    }
  }

  private async round(url: string, init: RequestInit & { headers: Record<string, string> }): Promise<Response> {
    const origin = this.baseUrl || window.location.origin;
    const timeout = new AbortController();
    const timer = setTimeout(() => timeout.abort(), this.timeout);
    const outer = init.signal;
    const onAbort = () => timeout.abort(outer?.reason);
    if (outer?.aborted) onAbort();
    else outer?.addEventListener('abort', onAbort);
    // Every request passes here, downloads and uploads included, so the cookie and the
    // header a write with it needs cannot be forgotten on one of them. Only a page on the
    // board's own origin may send the header: another origin's preflight is refused.
    const headers = { ...init.headers };
    const method = init.method ?? 'GET';
    if (this.usesCookie && method !== 'GET' && method !== 'HEAD') headers['X-Thrum-CSRF'] = '1';
    if (this.idle()) headers['X-Thrum-Idle'] = '1';
    try {
      return await this.fetchImpl(url, { ...init, headers, credentials: 'same-origin', signal: timeout.signal });
    } catch (e) {
      if (outer?.aborted) throw e;
      if (timeout.signal.aborted) throw new ApiError(0, 'network', `Cannot reach ${origin}: timed out.`);
      throw new ApiError(0, 'network', `Cannot reach ${origin}: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      clearTimeout(timer);
      outer?.removeEventListener('abort', onAbort);
    }
  }
}

const confirmJson = ({ password, code }: Confirm): Json => withCode({ password }, code);

async function errorOf(response: Response): Promise<ApiError> {
  const text = await response.text().catch(() => '');
  const wait = Number.parseInt(response.headers.get('retry-after') ?? '', 10);
  const retryAfter = Number.isNaN(wait) ? null : wait;
  let json: unknown;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    json = null;
  }
  if (json != null && typeof json === 'object' && !Array.isArray(json)) {
    const j = json as Json;
    const details = Array.isArray(j['details']) ? j['details'].map(String) : [];
    return new ApiError(
      response.status,
      typeof j['error'] === 'string' ? j['error'] : 'error',
      typeof j['message'] === 'string' ? j['message'] : `Request failed (HTTP ${response.status}).`,
      details,
      retryAfter,
    );
  }
  return new ApiError(
    response.status,
    'error',
    text.length > 0 && text.length < 300 ? text : `Request failed (HTTP ${response.status}).`,
    [],
    retryAfter,
  );
}

/** True for the error an aborted request rejects with. */
export const isAbort = (e: unknown): boolean => e instanceof DOMException && e.name === 'AbortError';
