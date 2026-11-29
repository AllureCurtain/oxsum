#!/usr/bin/env python3
"""Independently encode the accounting v1 fixtures using only Python stdlib."""
from pathlib import Path
import copy
import hashlib
import json
import struct
import uuid

BASE = Path(__file__).resolve().parents[1] / 'crates/verify/tests/fixtures/accounting'
TAGS = {
    'eventKind': ['financial', 'zeroClosure', 'usageAnchor', 'reportMarker', 'statementMarker', 'manifestMarker', 'periodSeal'],
    'purpose': ['Liabilities:Wallet', 'Equity:Bonus', 'Equity:Promo', 'Equity:PromoExpiry', 'Liabilities:CreditLine', 'Assets:CreditFacility', 'Assets:Cash', 'Income:Usage', 'Equity:Adjustments', 'Assets:Receivables', 'Income:PlanFees', 'Income:Discounts', 'Liabilities:UnearnedPlanFees', 'Liabilities:RefundPayable'],
    'owner': ['customer', 'business'],
    'layer': ['settled', 'pending', 'encumbrance'],
    'direction': ['debit', 'credit'],
    'schema': ['settlement', 'financialSource', 'usageAnchor', 'usageReport', 'statement', 'evidenceManifest', 'periodSeal'],
    'kind': ['hold', 'promoLot', 'subscription', 'operation', 'attempt', 'terms', 'usage', 'correction', 'artifact'],
}

def string(value):
    encoded = value.encode()
    return struct.pack('<Q', len(encoded)) + encoded

def uid(value):
    return uuid.UUID(value).bytes

def tag(kind, value):
    return bytes([TAGS[kind].index(value)])

def encode(r):
    out = string(r['protocol']) + struct.pack('<H', 1)
    out += b''.join(uid(r[k]) for k in ['deploymentId', 'businessId', 'customerId'])
    out += struct.pack('<Q', r['generation']) + uid(r['eventId'])
    out += struct.pack('<Q', r['position']) + tag('eventKind', r['eventKind'])
    out += struct.pack('<iq', r['bookingDay'], r['recordedMicros'])
    source = r['source']
    out += string(source['kind']) + uid(source['id']) + string(source['action'])
    out += struct.pack('<Q', source['revision']) + bytes.fromhex(source['fingerprint'])
    payload = r['payload']
    out += tag('schema', payload['schema']) + struct.pack('<H', payload['version']) + bytes.fromhex(payload['digest'])
    out += struct.pack('<Q', len(r['transactions']))
    for tx in r['transactions']:
        out += uid(tx['journalId']) + uid(tx['transactionId']) + string(tx['templateCode']) + bytes.fromhex(tx['templateDigest'])
        out += struct.pack('<Q', len(tx['entries']))
        for entry in tx['entries']:
            out += uid(entry['entryId']) + struct.pack('<I', entry['ordinal']) + uid(entry['accountId'])
            out += tag('purpose', entry['purpose']) + tag('owner', entry['owner']) + string(entry['unit'])
            out += tag('layer', entry['layer']) + tag('direction', entry['direction']) + struct.pack('<q', entry['minor'])
    out += struct.pack('<Q', len(r['references']))
    for ref in r['references']:
        out += tag('kind', ref['kind']) + uid(ref['id']) + bytes.fromhex(ref['digest'])
        out += struct.pack('<qqq', ref['reservedMinor'], ref['releasedMinor'], ref['chargedMinor'])
        out += b'\0' if 'purpose' not in ref else b'\1' + tag('purpose', ref['purpose'])
    return out

u = lambda n: str(uuid.UUID(int=n))
zero = dict(protocol='oxsum/accounting-evidence/v1', deploymentId=u(1), businessId=u(2), customerId=u(3), generation=1, eventId=u(4), position=0, eventKind='zeroClosure', bookingDay=0, recordedMicros=1, source=dict(kind='operation', id=u(5), action='close', revision=0, fingerprint='11'*32), payload=dict(schema='settlement', version=15, digest='22'*32), transactions=[], references=[])
financial = copy.deepcopy(zero)
financial.update(eventKind='financial', eventId=u(40), bookingDay=20786, recordedMicros=1795900000000000)
entries=[]
# Release the original 80 reserve and settle 30 in two original pools.
for layer, direction, purpose, owner, account, amount in [
    ('pending', 'credit', 'Liabilities:Wallet', 'customer', 31, 60),
    ('pending', 'credit', 'Equity:Bonus', 'customer', 32, 20),
    ('pending', 'debit', 'Income:Usage', 'business', 33, 80),
    ('settled', 'debit', 'Liabilities:Wallet', 'customer', 31, 10),
    ('settled', 'debit', 'Equity:Bonus', 'customer', 32, 20),
    ('settled', 'credit', 'Income:Usage', 'business', 33, 30),
]:
    ordinal=len(entries)+1
    entries.append(dict(entryId=u(100+ordinal), ordinal=ordinal, accountId=u(account), purpose=purpose, owner=owner, unit='OXSUM_CREDIT_MINOR', layer=layer, direction=direction, minor=amount))
financial['transactions']=[dict(journalId=u(9), transactionId=u(10), templateCode='oxsum/settle/v1', templateDigest='33'*32, entries=entries)]
financial['references']=[dict(kind='hold',id=u(50),digest='44'*32,reservedMinor=reserved,releasedMinor=reserved,chargedMinor=charged,purpose=purpose) for purpose,reserved,charged in [('Liabilities:Wallet',60,10),('Equity:Bonus',20,20)]]
financial['references'].append(dict(kind='operation',id=u(5),digest='55'*32,reservedMinor=0,releasedMinor=0,chargedMinor=0))
for name, record in [('zero-v1',zero), ('settlement-v1',financial)]:
    encoded=encode(record)
    digest=hashlib.sha256(string(record['protocol'])+encoded).hexdigest()
    (BASE/f'{name}.json').write_text(json.dumps(record,indent=2)+'\n')
    (BASE/f'{name}.hex').write_text(encoded.hex()+'\n')
    (BASE/f'{name}.sha256').write_text(digest+'\n')
    print(name,len(encoded),digest)
