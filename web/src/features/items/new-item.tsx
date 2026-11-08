// Files an item: its project (when the org has more than
// one), title, body, kind, screenshots; staff may also name a space (none: internal).
// Staff may file an epic: a title, a goal, a project and a space or none.
// Reporting a problem with a shipped item files a follow-up: the same form, its title
// prefilled, in the item's project and space.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Paperclip } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { useNavigate, useParams } from 'react-router-dom';
import { followUpTitle, humanize, itemKinds, staffItemKinds, type Item } from '../../api/models';
import { uploadAll } from '../../shared/lib/files';
import { AttachButton, PendingAttachments, useAttachments } from './attachments';
import { BackButton } from '../../shared/ui/back';
import { kindIcon, ProgressBar, QueryView, Readable, Segmented, Spinner, TopBar } from '../../shared/ui/common';
import { Field, SelectField } from '../../shared/ui/dialogs';
import { ErrorBody, useProjects, useSession, useShowError } from '../../shared/providers';

export function NewItemScreen() {
  const session = useSession();
  const navigate = useNavigate();
  const queries = useQueryClient();
  const showError = useShowError();
  const org = session.org!;
  const staff = session.isStaff;
  const projects = useProjects(org.key);
  const spaces = useQuery({
    queryKey: ['spaces', org.key],
    queryFn: () => session.request((api) => api.listSpaces(org.key)),
    enabled: staff,
  });
  const [kind, setKind] = useState<string>('bug');
  const [title, setTitle] = useState('');
  const [body, setBody] = useState('');
  const [spaceId, setSpaceId] = useState('');
  // The project the board shows is the first guess.
  const [projectChoice, setProjectChoice] = useState<string | null>(session.projectFilter);
  const [errors, setErrors] = useState<{ title?: string | null; project?: string | null }>({});
  const [busy, setBusy] = useState(false);
  const attachments = useAttachments();
  const epic = staff && kind === 'epic';

  const list = projects.data;
  const chosen = list?.some((p) => p.slug === projectChoice) ? projectChoice : null;
  /** The slug sent: the org's only project, else the one picked. */
  const project = list?.length === 1 ? list[0].slug : chosen;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const found = {
      title: title.trim() ? null : 'A title is required.',
      project: list && list.length > 1 && project == null ? 'Pick the project.' : null,
    };
    setErrors(found);
    if (found.title || found.project) return;
    setBusy(true);
    try {
      const files = epic ? [] : await uploadAll(session, org.key, attachments.files);
      const item = await session.request((api) =>
        api.createItem(org.key, {
          title: title.trim(),
          body: body.trim(),
          kind,
          project,
          // An epic may name a space too: its reporters and testers then read it.
          spaceId: staff && spaceId ? spaceId : null,
          files,
        }),
      );
      queries.setQueryData(['item', item.key], item);
      void queries.invalidateQueries({ queryKey: ['items', org.key] });
      navigate(`/items/${encodeURIComponent(item.key)}`, { replace: true });
    } catch (err) {
      await showError(err);
      setBusy(false);
    }
  };

  return (
    <div className="page">
      <TopBar leading={<BackButton />} title={<h1>{epic ? 'New epic' : 'New item'}</h1>} busy={busy} />
      <div className="page-body">
        <Readable width={720}>
          <form className="form" onSubmit={(e) => void submit(e)} noValidate>
            <Segmented
              value={kind}
              onChange={setKind}
              options={(staff ? staffItemKinds : itemKinds).map((k) => {
                const Icon = kindIcon(k);
                return {
                  value: k,
                  testId: `newitem.kind.${k}`,
                  label: (
                    <>
                      <Icon size={16} aria-hidden /> {humanize(k)}
                    </>
                  ),
                };
              })}
            />
            {projects.error != null ? (
              <ErrorBody error={projects.error} />
            ) : list == null ? (
              <ProgressBar />
            ) : (
              list.length > 1 && (
                <SelectField
                  label="Project"
                  value={chosen ?? ''}
                  onChange={(v) => setProjectChoice(v || null)}
                  error={errors.project}
                  testId="newitem.project"
                  options={[{ value: '', label: 'Pick the project' }, ...list.map((p) => ({ value: p.slug, label: p.name }))]}
                />
              )
            )}
            {epic && (
              <p className="muted small" data-testid="newitem.epicNote">
                An epic groups items of one project under one goal. It runs no station; add its members from its
                page. With a space, that space&apos;s reporters and testers read it, with only their members.
              </p>
            )}
            {staff &&
              (spaces.error != null ? (
                <ErrorBody error={spaces.error} />
              ) : spaces.data == null ? (
                <ProgressBar />
              ) : (
                // No space yet: every item staff file is internal.
                spaces.data.length > 0 && (
                  <SelectField
                    label="Space"
                    value={spaceId}
                    onChange={setSpaceId}
                    testId="newitem.space"
                    options={[
                      { value: '', label: 'Internal (no space)' },
                      ...spaces.data.map((c) => ({ value: c.id, label: c.name })),
                    ]}
                  />
                )
              ))}
            <Field label="Title" value={title} onChange={setTitle} error={errors.title} testId="newitem.title" />
            <Field
              label={epic ? 'The goal: the scope, and what done means (Markdown)' : 'What happened, or what is needed (Markdown)'}
              value={body}
              onChange={setBody}
              multiline
              rows={8}
              testId="newitem.body"
            />
            {!epic && <PendingAttachments files={attachments.files} onRemove={attachments.remove} />}
            {!epic && (
              <div>
                <AttachButton
                  onFiles={attachments.add}
                  disabled={busy}
                  className="btn outlined"
                  testId="newitem.attach"
                  label="Attach screenshots (or paste one)"
                >
                  <Paperclip size={18} aria-hidden /> Attach screenshots (or paste one)
                </AttachButton>
              </div>
            )}
            <button type="submit" className="btn filled wide" disabled={busy} data-testid="newitem.submit">
              {busy ? <Spinner size={18} /> : epic ? 'File epic' : 'File item'}
            </button>
          </form>
        </Readable>
      </div>
    </div>
  );
}

/** Report a problem with a shipped or released item: files a bug that follows it up. */
export function FollowUpScreen() {
  const { key = '' } = useParams();
  const session = useSession();
  const origin = useQuery({
    queryKey: ['item', key],
    queryFn: () => session.request((api) => api.getItem(key)),
  });
  return (
    <div className="page">
      <TopBar leading={<BackButton />} title={<h1>Report a problem</h1>} />
      <div className="page-body">
        <Readable width={720}>
          <QueryView query={origin}>{(it) => <FollowUpForm origin={it} />}</QueryView>
        </Readable>
      </div>
    </div>
  );
}

function FollowUpForm({ origin }: { origin: Item }) {
  const session = useSession();
  const navigate = useNavigate();
  const queries = useQueryClient();
  const showError = useShowError();
  const [title, setTitle] = useState(() => followUpTitle(origin));
  const [body, setBody] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const attachments = useAttachments();
  const org = origin.key.slice(0, origin.key.lastIndexOf('-'));

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const missing = title.trim() ? null : 'A title is required.';
    setError(missing);
    if (missing) return;
    setBusy(true);
    try {
      const files = await uploadAll(session, org, attachments.files);
      const item = await session.request((api) =>
        api.followUp(origin.key, { title: title.trim(), body: body.trim(), files }),
      );
      queries.setQueryData(['item', item.key], item);
      void queries.invalidateQueries({ queryKey: ['item', origin.key] });
      void queries.invalidateQueries({ queryKey: ['items', org] });
      navigate(`/items/${encodeURIComponent(item.key)}`, { replace: true });
    } catch (err) {
      await showError(err);
      setBusy(false);
    }
  };

  if (!origin.canFollowUp) {
    return (
      <p className="muted" data-testid="followup.closed">
        {origin.key} is not in Ship or closed as done: say what is wrong in its conversation instead.
      </p>
    );
  }
  return (
    <form className="form" onSubmit={(e) => void submit(e)} noValidate>
      <p className="muted small" data-testid="followup.note">
        About <span className="mono strong">{origin.key}</span> {origin.title}. A shipped item is not reopened: this
        files a new item linked to it, and the assistant asks you about it.
      </p>
      <Field label="Title" value={title} onChange={setTitle} error={error} testId="followup.title" />
      <Field
        label="What is wrong, and since when (Markdown)"
        value={body}
        onChange={setBody}
        multiline
        rows={8}
        testId="followup.body"
      />
      <PendingAttachments files={attachments.files} onRemove={attachments.remove} />
      <div>
        <AttachButton
          onFiles={attachments.add}
          disabled={busy}
          className="btn outlined"
          testId="followup.attach"
          label="Attach screenshots (or paste one)"
        >
          <Paperclip size={18} aria-hidden /> Attach screenshots (or paste one)
        </AttachButton>
      </div>
      <button type="submit" className="btn filled wide" disabled={busy} data-testid="followup.submit">
        {busy ? <Spinner size={18} /> : 'Report the problem'}
      </button>
    </form>
  );
}
