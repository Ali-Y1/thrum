import { describe, expect, it } from 'vitest';
import { partTag, partTitle, repoShortName, type PartLine, type PartWait } from '../../api/models';
import { layoutParts, partWaitsText } from './parts';

function part(key: string, number: number, o: { after?: string[]; waits?: PartWait[]; blocked?: boolean } = {}): PartLine {
  const waits = o.waits ?? [];
  return {
    key,
    title: `Part ${number}`,
    number,
    repository: 'api',
    state: 'build',
    outcome: null,
    after: o.after ?? waits.map((w) => w.key),
    waits,
    blocked: o.blocked ?? false,
    working: false,
    jobs: [],
    stack: null,
    branch: null,
    base: null,
    behind: false,
    pullRequest: null,
    waiting: null,
    needsYou: false,
  };
}

const places = (parts: PartLine[]) => Object.fromEntries(layoutParts(parts));

describe('layoutParts', () => {
  it('puts each part of a chain one layer after the one it waits for', () => {
    expect(places([part('AC-1.1', 1), part('AC-1.2', 2, { after: ['AC-1.1'] }), part('AC-1.3', 3, { after: ['AC-1.2'] })])).toEqual({
      'AC-1.1': [0, 0],
      'AC-1.2': [1, 0],
      'AC-1.3': [2, 0],
    });
  });

  it('a diamond: two parts side by side, the last after both', () => {
    expect(
      places([
        part('AC-1.4', 4, { after: ['AC-1.2', 'AC-1.3'] }),
        part('AC-1.1', 1),
        part('AC-1.3', 3, { after: ['AC-1.1'] }),
        part('AC-1.2', 2, { after: ['AC-1.1'] }),
      ]),
    ).toEqual({ 'AC-1.1': [0, 0], 'AC-1.2': [1, 0], 'AC-1.3': [1, 1], 'AC-1.4': [2, 0] });
  });

  it('the longest chain decides the layer', () => {
    const p = places([part('AC-1.1', 1), part('AC-1.2', 2, { after: ['AC-1.1'] }), part('AC-1.3', 3, { after: ['AC-1.1', 'AC-1.2'] })]);
    expect(p['AC-1.3']).toEqual([2, 0]);
  });

  it('unknown links and circles count as none', () => {
    const p = places([
      part('AC-1.1', 1, { after: ['AC-1.99'] }),
      part('AC-1.2', 2, { after: ['AC-1.3'] }),
      part('AC-1.3', 3, { after: ['AC-1.2'] }),
    ]);
    expect(p['AC-1.1']).toEqual([0, 0]);
    expect(Object.keys(p)).toHaveLength(3);
  });
});

describe('partWaitsText', () => {
  it('says what still holds a part', () => {
    const p = part('AC-1.3', 3, {
      blocked: true,
      waits: [
        { key: 'AC-1.1', until: 'stack', reached: false },
        { key: 'AC-1.2', until: 'merged', reached: false },
        { key: 'AC-1.0', until: 'merged', reached: true },
      ],
    });
    expect(partWaitsText(p)).toBe('Waits for AC-1.1 to pass its build, AC-1.2 to be merged');
    expect(partWaitsText(part('AC-1.4', 4))).toBe('Its build waits');
  });
});

describe("a part's tag and title", () => {
  it('strips a leading [repo i/n] from the title', () => {
    expect(partTitle({ title: '[api 1/2] api: accept a discount code' })).toBe('api: accept a discount code');
    expect(partTitle({ title: '[acme-web 2/3]   Show it' })).toBe('Show it');
    expect(partTitle({ title: 'api: no prefix [api 1/2]' })).toBe('api: no prefix [api 1/2]');
    expect(partTitle({ title: '[api 1/2]' })).toBe('[api 1/2]');
  });

  it("names the repository short: the title's name, else without the owner and the words its siblings share", () => {
    const api = { title: 'Accept it', repository: 'acme/acme-api' };
    const web = { title: 'Show it', repository: 'acme-web' };
    expect(repoShortName({ title: '[api 1/2] x', repository: 'acme-api' })).toBe('api');
    expect(repoShortName(api, [api, web])).toBe('api');
    expect(repoShortName(web, [api, web])).toBe('web');
    expect(repoShortName(api, [api])).toBe('acme-api');
    expect(repoShortName({ title: 'x', repository: 'thrum' }, [{ repository: 'thrum' }, { repository: 'infra' }])).toBe('thrum');
  });

  it('puts the stack place before the name', () => {
    const p = { ...part('AC-6.1', 1), repository: 'acme-api', title: '[api 1/2] x', stack: { index: 1, size: 2 } };
    expect(partTag(p)).toBe('1/2 api');
    expect(partTag({ ...p, stack: null })).toBe('api');
  });
});
