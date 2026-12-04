#!/usr/bin/env python3
"""Paired public-call experiment; source preparation/builds are outside timings."""
import argparse,hashlib,json,os,platform,subprocess,sys,tarfile,time
from pathlib import Path

BASELINE='660be2b93f88b12b2d62b11e4b8ed3e62c904093'

def source_digest(root):
    digest=hashlib.sha256()
    for path in sorted((root/'src').rglob('*')):
        if path.is_file():
            relative=path.relative_to(root).as_posix().encode();data=path.read_bytes()
            digest.update(len(relative).to_bytes(8,'little'));digest.update(relative)
            digest.update(len(data).to_bytes(8,'little'));digest.update(data)
    return digest.hexdigest()

def run(args,**kwargs):
    try:return subprocess.run([str(x) for x in args],check=True,**kwargs)
    except subprocess.CalledProcessError as error:
        if error.stderr:print(error.stderr,file=sys.stderr)
        raise

def main():
    p=argparse.ArgumentParser();p.add_argument('--core',type=Path,required=True)
    p.add_argument('--output',type=Path,required=True);p.add_argument('--processes',type=int,default=5)
    a=p.parse_args();root=Path(__file__).resolve().parents[2];out=a.output.resolve();core=a.core.resolve()
    if not 3<=a.processes<=15:p.error('3..15 independent processes required')
    out.mkdir(parents=True,exist_ok=True)
    manifest={'schema':1,'keep':[{'path':'.','reason':'Active exact baseline and candidate inputs/results for the required paired benchmark; retire generated outputs after publication.'}],'safe_to_remove':[]}
    (out/'storage-retention.json').write_text(json.dumps(manifest,indent=2)+'\n')
    archive=out/'baseline.tar'
    with archive.open('wb') as f:run(['git','-C',root,'archive',BASELINE,'Cargo.toml','src'],stdout=f)
    baseline=out/'baseline';baseline.mkdir(exist_ok=True)
    with tarfile.open(archive) as tar:tar.extractall(baseline,filter='data')
    cargo=baseline/'Cargo.toml';cargo.write_text(cargo.read_text().replace('name = "ink-lowering-js"','name = "ink-lowering-js-baseline"',1))
    frozen=out/'inputs';frozen.mkdir(exist_ok=True)
    for name in ['run.py','worker.mjs','emit.rs']:(frozen/name).write_bytes((Path(__file__).parent/name).read_bytes())
    source_hashes={'candidate_source_sha256':source_digest(root),'core_source_sha256':source_digest(core)}
    harness=out/'emitter';(harness/'src').mkdir(parents=True,exist_ok=True)
    q=lambda path:json.dumps(str(path))
    (harness/'Cargo.toml').write_text(f'''[package]
name="ink-nested-demand-emitter"
version="0.0.0"
edition="2021"
[workspace]
[dependencies]
ink-core={{path={q(core)}}}
baseline={{package="ink-lowering-js-baseline",path={q(baseline)}}}
candidate={{package="ink-lowering-js",path={q(root)}}}
serde_json="1"
[patch."https://github.com/siliconjungle/ink-lang"]
ink-core={{path={q(core)}}}
''')
    (harness/'src/main.rs').write_bytes((frozen/'emit.rs').read_bytes())
    reproduction_lock=Path(__file__).parent/'Cargo.lock'
    if reproduction_lock.is_file():(harness/'Cargo.lock').write_bytes(reproduction_lock.read_bytes())
    with (out/'prepare.log').open('w') as log:run(['ink-cache','prepare-sources',harness],stdout=log,stderr=subprocess.STDOUT)
    env={**os.environ,'CARGO_PROFILE_DEV_DEBUG':'0','CARGO_PROFILE_TEST_DEBUG':'0','CARGO_INCREMENTAL':'0','CARGO_BUILD_JOBS':'2'}
    command=['cargo','run',*(['--locked'] if reproduction_lock.is_file() else []),'--manifest-path',harness/'Cargo.toml','--',out/'modules']
    with (out/'build.log').open('w') as log:run(command,env=env,stdout=log,stderr=subprocess.STDOUT)
    runs=[]
    for process in range(a.processes):
        pair={}
        for variant in (['candidate','baseline'] if process%2 else ['baseline','candidate']):
            result=run(['node',frozen/'worker.mjs',out/'modules',process,variant],capture_output=True,text=True)
            pair[variant]=json.loads(result.stdout)
        rows=[]
        for before,after in zip(pair['baseline']['rows'],pair['candidate']['rows']):
            assert all(before[k]==after[k] for k in ['width','name','size','boundary'])
            samples={'baseline':before['samples']['baseline'],'candidate':after['samples']['candidate']}
            assert all(len(values)==7 for values in samples.values()),'missing raw acquisition rounds'
            rows.append({**before,**after,'samples':samples,'baseline_iterations':before['iterations'],'candidate_iterations':after['iterations']})
        runs.append(dict(ordinal=process,rows=rows,artifacts=pair['baseline']['artifacts']+pair['candidate']['artifacts'],
            consumed={variant:row['consumed'] for variant,row in pair.items()},separate_variant_processes=True))
        print(f'completed independent process pair {process+1}/{a.processes}',flush=True)
    import statistics
    groups={}
    for result in runs:
        for row in result['rows']:groups.setdefault((row['width'],row['name'],row['size'],row['boundary']),[]).append(row)
    summary=[]
    for key,rows in groups.items():
        ratios=[r['baseline_ns']/r['candidate_ns'] for r in rows]
        summary.append(dict(zip(['width','name','size','boundary'],key)),)
        summary[-1].update(median_speedup=statistics.median(ratios),process_speedups=ratios,
            baseline_ns=statistics.median(r['baseline_ns'] for r in rows),candidate_ns=statistics.median(r['candidate_ns'] for r in rows))
    report={'schema':1,'baseline_revision':BASELINE,'candidate_head':run(['git','-C',root,'rev-parse','HEAD'],capture_output=True,text=True).stdout.strip(),
        **source_hashes,'reproduction_lock_sha256':hashlib.sha256((harness/'Cargo.lock').read_bytes()).hexdigest(),
        'node':run(['node','--version'],capture_output=True,text=True).stdout.strip(),'machine':platform.platform(),
        'created_at':time.time(),'processes':runs,'summary':summary,'scope':'Each variant runs in a separate fresh process; pair order alternates. functions/call use the trusted caller ABI; binary includes checked input decoding and complete result encoding. Generated fixtures and independent reference oracles; no game or universal performance claim.'}
    if source_hashes!={'candidate_source_sha256':source_digest(root),'core_source_sha256':source_digest(core)}:
        raise RuntimeError('Source changed during the benchmark; discard these observations')
    (out/'results.json').write_text(json.dumps(report,indent=2)+'\n')
    selected=[r for r in summary if r['width']==32 and r['boundary']=='functions' and (r['size']==2048 or r['name'] in ['direct','inner','whole','flat'])]
    print(json.dumps({'selected_summary':selected,'results':str(out/'results.json')},indent=2))

if __name__=='__main__':main()
