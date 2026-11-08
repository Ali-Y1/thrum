import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { useParams } from 'react-router-dom';
import type { Contract, Item } from '../../api/models';
import { orgOf } from '../../shared/session';
import { BackButton, useBack } from '../../shared/ui/back';
import { QueryView, Readable, TopBar } from '../../shared/ui/common';
import { Field } from '../../shared/ui/dialogs';
import { useBusy, useSession } from '../../shared/providers';

/** Staff edit the item contract: directive, context, verification. */
export function ContractEditor() {
  const { key = '' } = useParams();
  const session = useSession();
  const item = useQuery({
    queryKey: ['item', key],
    queryFn: () => session.request((api) => api.getItem(key)),
  });
  return (
    <div className="page">
      <QueryView query={item}>{(it) => <ContractForm item={it} />}</QueryView>
    </div>
  );
}

function ContractForm({ item }: { item: Item }) {
  const session = useSession();
  const queries = useQueryClient();
  const back = useBack(`/items/${encodeURIComponent(item.key)}`);
  const { busy, run } = useBusy();
  const [directive, setDirective] = useState(item.contract?.directive ?? '');
  const [context, setContext] = useState(item.contract?.context ?? '');
  const [verification, setVerification] = useState(item.contract?.verification ?? '');
  const save = async () => {
    const contract: Contract = {
      directive: directive.trim(),
      context: context.trim(),
      verification: verification.trim(),
    };
    const ok = await run(async () => {
      const next = await session.request((api) => api.putContract(item.key, contract));
      queries.setQueryData(['item', item.key], next);
      void queries.invalidateQueries({ queryKey: ['items', orgOf(item.key)] });
    });
    if (ok) back();
  };
  return (
    <>
      <TopBar
        leading={<BackButton fallback={`/items/${encodeURIComponent(item.key)}`} />}
        title={<h1>Contract of {item.key}</h1>}
        busy={busy}
        actions={
          <button className="btn text" disabled={busy} onClick={() => void save()} data-testid="contract.save">
            Save
          </button>
        }
      />
      <div className="page-body">
        <Readable width={720}>
          <Field
            label="Directive"
            hint="What should be true afterwards, and what is out of scope"
            value={directive}
            onChange={setDirective}
            multiline
            rows={5}
            testId="contract.directive"
          />
          <Field
            label="Context"
            hint="Where it happens, with pointers"
            value={context}
            onChange={setContext}
            multiline
            rows={5}
            testId="contract.context"
          />
          <Field
            label="Verification"
            hint="How a tester proves it on stage"
            value={verification}
            onChange={setVerification}
            multiline
            rows={5}
            testId="contract.verification"
          />
        </Readable>
      </div>
    </>
  );
}
