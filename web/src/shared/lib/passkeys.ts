// Passkeys in the browser. The board speaks JSON with bytes in base64url; WebAuthn wants
// ArrayBuffers. Converted by hand, since not every browser has `parseRequestOptionsFromJSON`.

import type { Json } from '../../api/models';

/** A sentence for the person, when a passkey could not be used. */
export class PasskeyError extends Error {}

/** Whether this browser can use passkeys at all (a secure context, a WebAuthn API). */
export const passkeysSupported = (): boolean => typeof navigator !== 'undefined' && navigator.credentials != null;

export function fromBase64url(text: string): ArrayBuffer {
  const base64 = text.replaceAll('-', '+').replaceAll('_', '/');
  const binary = atob(base64.padEnd(base64.length + ((4 - (base64.length % 4)) % 4), '='));
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes.buffer;
}

/** Unpadded, as the board requires. */
export function toBase64url(data: ArrayBuffer): string {
  let binary = '';
  for (const byte of new Uint8Array(data)) binary += String.fromCharCode(byte);
  return btoa(binary).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '');
}

type Descriptor = Omit<PublicKeyCredentialDescriptor, 'id'> & { id: string };

const descriptors = (list: Descriptor[] | undefined) => list?.map((d) => ({ ...d, id: fromBase64url(d.id) }));

/** `options.publicKey` of `CreationChallengeResponse`, as `navigator.credentials.create` takes it. */
export function creationOptions(options: Json): CredentialCreationOptions {
  const key = options['publicKey'] as unknown as Omit<
    PublicKeyCredentialCreationOptions,
    'challenge' | 'user' | 'excludeCredentials'
  > & {
    challenge: string;
    user: Omit<PublicKeyCredentialUserEntity, 'id'> & { id: string };
    excludeCredentials?: Descriptor[];
  };
  return {
    publicKey: {
      ...key,
      challenge: fromBase64url(key.challenge),
      user: { ...key.user, id: fromBase64url(key.user.id) },
      excludeCredentials: descriptors(key.excludeCredentials),
    },
  };
}

/** `options.publicKey` of `RequestChallengeResponse`, as `navigator.credentials.get` takes it. */
export function requestOptions(options: Json): CredentialRequestOptions {
  const key = options['publicKey'] as unknown as Omit<
    PublicKeyCredentialRequestOptions,
    'challenge' | 'allowCredentials'
  > & { challenge: string; allowCredentials?: Descriptor[] };
  return {
    publicKey: {
      ...key,
      challenge: fromBase64url(key.challenge),
      allowCredentials: descriptors(key.allowCredentials),
    },
  };
}

const credentialJson = (credential: PublicKeyCredential, response: Json): Json => ({
  id: credential.id,
  rawId: toBase64url(credential.rawId),
  type: credential.type,
  extensions: credential.getClientExtensionResults() as Json,
  response,
});

/** A created credential as `RegisterPublicKeyCredential`. */
export function registrationJson(credential: PublicKeyCredential): Json {
  const response = credential.response as AuthenticatorAttestationResponse;
  return credentialJson(credential, {
    attestationObject: toBase64url(response.attestationObject),
    clientDataJSON: toBase64url(response.clientDataJSON),
    transports: response.getTransports?.() ?? null,
  });
}

/** A signed challenge as `PublicKeyCredential`. */
export function assertionJson(credential: PublicKeyCredential): Json {
  const response = credential.response as AuthenticatorAssertionResponse;
  return credentialJson(credential, {
    authenticatorData: toBase64url(response.authenticatorData),
    clientDataJSON: toBase64url(response.clientDataJSON),
    signature: toBase64url(response.signature),
    userHandle: response.userHandle ? toBase64url(response.userHandle) : null,
  });
}

/** What the browser's refusal means. It says the same for a cancelled prompt and a timeout. */
function plainly(e: unknown): unknown {
  if (!(e instanceof DOMException)) return e;
  switch (e.name) {
    case 'NotAllowedError':
    case 'AbortError':
      return new PasskeyError('No passkey was used. Try again, or use another way.');
    case 'InvalidStateError':
      return new PasskeyError('This device already holds a passkey for this account.');
    case 'SecurityError':
      return new PasskeyError("This address is not the board's public address, so passkeys cannot work here.");
    default:
      return new PasskeyError(`The browser could not use a passkey: ${e.message}`);
  }
}

async function ask(call: () => Promise<Credential | null>): Promise<PublicKeyCredential> {
  if (!passkeysSupported()) throw new PasskeyError('This browser cannot use passkeys here.');
  let credential: Credential | null;
  try {
    credential = await call();
  } catch (e) {
    throw plainly(e);
  }
  if (!credential) throw new PasskeyError('No passkey was used. Try again, or use another way.');
  return credential as PublicKeyCredential;
}

/** Asks the browser for a new passkey; its answer goes to `POST /me/mfa/passkeys`. */
export async function createPasskey(options: Json): Promise<Json> {
  return registrationJson(await ask(() => navigator.credentials.create(creationOptions(options))));
}

/** Asks the browser to sign the board's challenge; its answer goes to `POST /auth/mfa`. */
export async function signWithPasskey(options: Json): Promise<Json> {
  return assertionJson(await ask(() => navigator.credentials.get(requestOptions(options))));
}
