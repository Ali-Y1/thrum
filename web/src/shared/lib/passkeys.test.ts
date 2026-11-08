import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  assertionJson,
  createPasskey,
  creationOptions,
  fromBase64url,
  PasskeyError,
  passkeysSupported,
  registrationJson,
  requestOptions,
  signWithPasskey,
  toBase64url,
} from './passkeys';

const bytes = (...values: number[]) => new Uint8Array(values).buffer;
const list = (b: BufferSource | undefined) => [...new Uint8Array(b as ArrayBuffer)];

function fakeCredentials(value: Partial<CredentialsContainer>) {
  Object.defineProperty(navigator, 'credentials', { configurable: true, value });
}

afterEach(() => {
  Object.defineProperty(navigator, 'credentials', { configurable: true, value: undefined });
});

describe('base64url', () => {
  it('turns the two characters base64 differs on, and leaves no padding: the board refuses it', () => {
    expect(toBase64url(bytes(0xfb, 0xff, 0xfe))).toBe('-__-');
    expect(toBase64url(bytes(1))).toBe('AQ');
    expect(toBase64url(bytes(1, 2))).toBe('AQI');
  });

  it('reads what it writes, at every length padding would differ', () => {
    for (let n = 0; n < 8; n++) {
      const data = Array.from({ length: n }, (_, i) => 250 - i * 3);
      expect(list(fromBase64url(toBase64url(bytes(...data))))).toEqual(data);
    }
  });
});

describe('the options the board sends', () => {
  it('become bytes for navigator.credentials.create, the rest untouched', () => {
    const options = creationOptions({
      publicKey: {
        rp: { id: 'board.example', name: 'thrum' },
        user: { id: 'AQI', name: 'a@b.c', displayName: 'A' },
        challenge: 'AwQ',
        pubKeyCredParams: [{ type: 'public-key', alg: -7 }],
        timeout: 60000,
        excludeCredentials: [{ type: 'public-key', id: 'BQ' }],
        authenticatorSelection: { userVerification: 'required' },
      },
    });
    const key = options.publicKey!;
    expect(list(key.challenge)).toEqual([3, 4]);
    expect(list(key.user.id)).toEqual([1, 2]);
    expect(list(key.excludeCredentials![0].id)).toEqual([5]);
    expect(key.rp).toEqual({ id: 'board.example', name: 'thrum' });
    expect(key.user.name).toBe('a@b.c');
    expect(key.authenticatorSelection).toEqual({ userVerification: 'required' });
    expect(key.timeout).toBe(60000);
  });

  it('become bytes for navigator.credentials.get', () => {
    const options = requestOptions({
      publicKey: {
        challenge: 'AwQ',
        rpId: 'board.example',
        allowCredentials: [{ type: 'public-key', id: 'BQ', transports: ['internal'] }],
        userVerification: 'required',
      },
    });
    const key = options.publicKey!;
    expect(list(key.challenge)).toEqual([3, 4]);
    expect(list(key.allowCredentials![0].id)).toEqual([5]);
    expect(key.allowCredentials![0].transports).toEqual(['internal']);
    expect(key.rpId).toBe('board.example');
  });

  it('take no list the board left out', () => {
    expect(requestOptions({ publicKey: { challenge: 'AQ' } }).publicKey!.allowCredentials).toBeUndefined();
  });
});

const created = {
  id: 'BQ',
  rawId: bytes(5),
  type: 'public-key',
  getClientExtensionResults: () => ({ credProps: { rk: true } }),
  response: {
    attestationObject: bytes(6),
    clientDataJSON: bytes(7),
    getTransports: () => ['internal', 'hybrid'],
  },
} as unknown as PublicKeyCredential;

const asserted = {
  id: 'BQ',
  rawId: bytes(5),
  type: 'public-key',
  getClientExtensionResults: () => ({}),
  response: {
    authenticatorData: bytes(6),
    clientDataJSON: bytes(7),
    signature: bytes(8),
    userHandle: null,
  },
} as unknown as PublicKeyCredential;

describe('what the browser answers', () => {
  it('goes to the board as RegisterPublicKeyCredential', () => {
    expect(registrationJson(created)).toEqual({
      id: 'BQ',
      rawId: 'BQ',
      type: 'public-key',
      extensions: { credProps: { rk: true } },
      response: { attestationObject: 'Bg', clientDataJSON: 'Bw', transports: ['internal', 'hybrid'] },
    });
  });

  it('goes to the board as PublicKeyCredential, with no user handle when there is none', () => {
    expect(assertionJson(asserted)).toEqual({
      id: 'BQ',
      rawId: 'BQ',
      type: 'public-key',
      extensions: {},
      response: { authenticatorData: 'Bg', clientDataJSON: 'Bw', signature: 'CA', userHandle: null },
    });
  });
});

describe('asking the browser', () => {
  it('says when this browser has no passkeys', async () => {
    expect(passkeysSupported()).toBe(false);
    await expect(signWithPasskey({ publicKey: { challenge: 'AQ' } })).rejects.toBeInstanceOf(PasskeyError);
  });

  it('passes the options through and answers in JSON', async () => {
    const get = vi.fn().mockResolvedValue(asserted);
    fakeCredentials({ get });
    expect(passkeysSupported()).toBe(true);
    const answer = await signWithPasskey({ publicKey: { challenge: 'AQ' } });
    expect(list(get.mock.calls[0][0].publicKey.challenge)).toEqual([1]);
    expect(answer['rawId']).toBe('BQ');
  });

  it('says plainly why a passkey was not used', async () => {
    const refusedWith = async (name: string) => {
      fakeCredentials({ create: vi.fn().mockRejectedValue(new DOMException('raw browser text', name)) });
      const options = { publicKey: { challenge: 'AQ', user: { id: 'AQ', name: 'a', displayName: 'a' } } };
      return createPasskey(options).catch((e: unknown) => (e as Error).message);
    };
    expect(await refusedWith('NotAllowedError')).toBe('No passkey was used. Try again, or use another way.');
    expect(await refusedWith('InvalidStateError')).toBe('This device already holds a passkey for this account.');
    expect(await refusedWith('SecurityError')).toContain('public address');
    expect(await refusedWith('UnknownError')).toContain('raw browser text');
  });
});
