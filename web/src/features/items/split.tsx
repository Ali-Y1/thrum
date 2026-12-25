// Staff split an item in Build into parts by hand, or add parts to one already split
// (`POST /items/{key}/parts`): each part a title, one of the project's repositories, its tasks,
// and the parts it waits for; a part may take over a pull request the item links.

import { Plus, Trash2 } from 'lucide-react';
import { useState } from 'react';
import type { PartLine, SplitPart } from '../../api/models';
import { IconButton } from '../../shared/ui/common';
import { DialogShell, Field, SelectField } from '../../shared/ui/dialogs';

type Close<T> = (value?: T) => void;

/** How a part waits for another: once it is merged, or stacked on its passed build. */
export type Wait = 'none' | 'merged' | 'stack';

/** A part as the dialog holds it, before it is sent. */
export interface PartDraft {
  title: string;
  repository: string;
  tasks: string;
  /** By part number: how it waits for that part. */
  waits: Record<number, Wait>;
  pullRequest: string;
}

export const emptyDraft = (repository: string): PartDraft => ({
  title: '',
  repository,
  tasks: '',
  waits: {},
  pullRequest: '',
});

/**
 * The parts to send for [drafts], numbered after the [existing] parts, or every problem at once
 * (as the board would list them): a first split needs two parts, each part a title, a
 * repository and its tasks, and a part stacks on another of its repository only, on one at most.
 */
export function splitParts(
  drafts: PartDraft[],
  existing: PartLine[],
): { parts: SplitPart[]; problems: string[] } {
  const problems: string[] = [];
  if (existing.length === 0 && drafts.length < 2) problems.push('A first split needs two parts at least.');
  const repositoryOf = (n: number) =>
    n <= existing.length
      ? existing.find((p) => p.number === n)?.repository
      : drafts[n - existing.length - 1]?.repository;
  const parts = drafts.map((d, i) => {
    const number = existing.length + i + 1;
    const name = `Part ${number}`;
    if (!d.title.trim()) problems.push(`${name}: a title is needed.`);
    if (!d.repository) problems.push(`${name}: choose its repository.`);
    if (!d.tasks.trim()) problems.push(`${name}: say what it does.`);
    const after: SplitPart['after'] = [];
    const stacks: number[] = [];
    for (const [k, wait] of Object.entries(d.waits).sort(([a], [b]) => Number(a) - Number(b))) {
      const on = Number(k);
      if (wait === 'merged') after.push(on);
      if (wait === 'stack') {
        stacks.push(on);
        after.push({ part: on, wait: 'stack' });
        if (repositoryOf(on) !== d.repository) {
          problems.push(`${name}: it stacks on part ${on}, which is in another repository.`);
        }
      }
    }
    if (stacks.length > 1) problems.push(`${name}: it stacks on one part at most.`);
    const part: SplitPart = { title: d.title.trim(), repository: d.repository, tasks: d.tasks.trim(), after };
    if (d.pullRequest.trim()) part.pullRequest = d.pullRequest.trim();
    return part;
  });
  return { parts, problems };
}

const waitOptions = [
  { value: 'none', label: "Doesn't wait" },
  { value: 'merged', label: 'Waits until merged' },
  { value: 'stack', label: 'Stacks on its build' },
];

export function SplitDialog({
  itemKey,
  existing,
  repositories,
  pullRequests,
  close,
}: {
  itemKey: string;
  existing: PartLine[];
  repositories: string[];
  /** The pull requests the item links, a part may take one over. */
  pullRequests: string[];
  close: Close<SplitPart[]>;
}) {
  const first = repositories[0] ?? '';
  const [drafts, setDrafts] = useState<PartDraft[]>(
    existing.length === 0 ? [emptyDraft(first), emptyDraft(first)] : [emptyDraft(first)],
  );
  const [problems, setProblems] = useState<string[]>([]);
  const change = (i: number, next: Partial<PartDraft>) =>
    setDrafts((all) => all.map((d, j) => (j === i ? { ...d, ...next } : d)));
  const submit = () => {
    const { parts, problems: found } = splitParts(drafts, existing);
    setProblems(found);
    if (found.length === 0) close(parts);
  };
  const adding = existing.length > 0;
  return (
    <DialogShell
      title={adding ? `Add parts to ${itemKey}` : `Split ${itemKey} into parts`}
      width={640}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="split.submit">
            {adding ? 'Add parts' : 'Split'}
          </button>
        </>
      }
    >
      <p className="small muted">
        Each part is built on its own branch, with its own pull request; the item follows its parts and goes to Test with
        the last one merged. A part that waits starts its build once the parts it waits for are merged, or, stacked,
        once their build passed.
      </p>
      {repositories.length === 0 && (
        <p className="callout warning" data-testid="split.noRepositories">
          The project has no repository yet. Add one in Settings → Projects first.
        </p>
      )}
      {drafts.map((d, i) => {
        const number = existing.length + i + 1;
        const earlier = [
          ...existing.map((p) => ({ number: p.number, label: `${p.key} ${p.title}` })),
          ...drafts.slice(0, i).map((e, j) => ({
            number: existing.length + j + 1,
            label: `Part ${existing.length + j + 1}${e.title.trim() ? ` ${e.title.trim()}` : ''}`,
          })),
        ];
        return (
          <fieldset key={i} className="card stack" data-testid={`split.part.${number}`}>
            <legend className="row">
              <strong>Part {number}</strong>
              {drafts.length > (adding ? 1 : 2) && (
                <IconButton
                  icon={Trash2}
                  size={16}
                  label={`Remove part ${number}`}
                  onClick={() => setDrafts((all) => all.filter((_, j) => j !== i))}
                  testId={`split.remove.${number}`}
                />
              )}
            </legend>
            <Field
              label="Title"
              value={d.title}
              onChange={(title) => change(i, { title })}
              autoFocus={i === 0}
              testId={`split.title.${number}`}
            />
            <SelectField
              label="Repository"
              value={d.repository}
              onChange={(repository) => change(i, { repository })}
              options={repositories.map((r) => ({ value: r, label: r }))}
              testId={`split.repository.${number}`}
            />
            <Field
              label="Tasks"
              value={d.tasks}
              onChange={(tasks) => change(i, { tasks })}
              multiline
              rows={4}
              hint="- [ ] What this part changes, in Markdown"
              testId={`split.tasks.${number}`}
            />
            {earlier.map((e) => (
              <SelectField
                key={e.number}
                label={`On ${e.label}`}
                value={d.waits[e.number] ?? 'none'}
                onChange={(w) => change(i, { waits: { ...d.waits, [e.number]: w as Wait } })}
                options={waitOptions}
                testId={`split.wait.${number}.${e.number}`}
              />
            ))}
            {pullRequests.length > 0 && (
              <SelectField
                label="Takes over a pull request"
                value={d.pullRequest}
                onChange={(pullRequest) => change(i, { pullRequest })}
                options={[{ value: '', label: 'None: its build opens one' }, ...pullRequests.map((u) => ({ value: u, label: u }))]}
                testId={`split.pullRequest.${number}`}
              />
            )}
          </fieldset>
        );
      })}
      <button
        type="button"
        className="btn text"
        onClick={() => setDrafts((all) => [...all, emptyDraft(first)])}
        data-testid="split.add"
      >
        <Plus size={16} aria-hidden /> Another part
      </button>
      {problems.length > 0 && (
        <ul className="error-text" data-testid="split.problems">
          {problems.map((p) => (
            <li key={p}>{p}</li>
          ))}
        </ul>
      )}
    </DialogShell>
  );
}
