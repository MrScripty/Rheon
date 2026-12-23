from generated_fixtures import fixture
import csv
import fnmatch
import re
import json
from pathlib import Path
import shutil
import tempfile
import subprocess
import unittest
import textwrap
from PIL import Image
from verify_column_interface import ROOT,verify

def ci_path_ledger():
    # Use this checkout's tracked inventory, excluding another lane's examples
    # and any untracked probes. The same returned rows drive the actual test.
    examples=subprocess.check_output(['git','ls-files','--','examples/*.rs'],cwd=ROOT,text=True).splitlines()
    required=examples+['tools/verify_column_interface.py','tools/test_column_interface_verifier.py','tools/generated_fixtures.py']
    text=(ROOT/'.github/workflows/rust-rheon.yml').read_text();controls=[]
    for event in ('pull_request','push'):
        section=re.split(r'\n  [a-z_]+:',text.split('  '+event+':\n',1)[1],maxsplit=1)[0]
        paths=re.findall(r"^      - '([^']+)'$",section,re.MULTILINE)
        for path in required:
            controls.append(dict(event=event,path=path,matched_patterns=[pattern for pattern in paths if fnmatch.fnmatchcase(path,pattern)]))
    return dict(tracked_examples=examples,additional_paths=required[len(examples):],controls=controls)

def verify_split_ci_budget(frozen,current):
    """Retain exact workloads/pins with the approved split and isolated setup.

    This intentionally verifies this one layout, not general YAML. The original
    snapshot remains immutable. The reference flow tests add one pinned Python
    dependency and limit BLAS to one thread. Both edits are matched exactly.
    """
    def require(ok,message):
        if not ok:raise ValueError(message)
    def steps(body):
        # Split at actual step starts, then normalize only their common indent
        # and action-version comments; all command/assertion bytes stay exact.
        starts=list(re.finditer(r'(?m)^([ ]*)- (?:uses|name):',body))
        result=[]
        for i,start in enumerate(starts):
            block=body[start.start():starts[i+1].start() if i+1<len(starts) else len(body)]
            block=textwrap.dedent(block).rstrip()+'\n'
            block=re.sub(r'(?m)^((?:- |  )uses: [^ #]+) #.*$',r'\1',block)
            result.append(block)
        return result
    old=steps(frozen.split('    steps:\n',1)[1])
    require(len(old)==8,'immutable former eight-step baseline')
    # Only this reviewed bootstrap replacement departs from the frozen setup.
    # Do not discard arbitrary setup steps or normalize their command bodies.
    require(old[2]==(
        '- name: Select official pinned Rust toolchain\n'
        '  run: |\n'
        '    rustup toolchain install 1.92.0 --profile minimal --component rustfmt --component clippy\n'
        '    rustc --version --verbose\n'
        '    cargo --version\n'), 'immutable former Rust setup')
    def revise(index,before,after):
        require(old[index].count(before)==1,'immutable former step: '+before.strip())
        old[index]=old[index].replace(before,after)
    revise(1,' numpy==2.3.5\n',' numpy==2.3.5 scipy==1.17.0\n')
    revise(6,'- name: Real comparison harness lifecycle tests\n','- name: Real comparison harness lifecycle tests\n'
        '  env:\n'
        '    # The small reference solves spin BLAS threads: 68 CPU minutes against\n'
        '    # under 2 with one thread.\n'
        "    OPENBLAS_NUM_THREADS: '1'\n")
    isolated_setup='- name: Select official pinned Rust toolchain\n  run: python3 tools/setup_ci_rust.py\n'
    bootstrap_contracts=(
        '- name: Check isolated Rust bootstrap contracts\n'
        '  run: |\n'
        '    python3 -m unittest discover -s tools -p test_setup_ci_rust.py\n'
        '    python3 -O -m unittest discover -s tools -p test_setup_ci_rust.py\n')
    matches=list(re.finditer(r'^  ([a-z-]+):\n(.*?)(?=^  [a-z-]+:|\Z)',current.split('jobs:\n',1)[1],re.M|re.S))
    require(len(matches)==3,'exact job inventory without duplicates')
    parsed={m.group(1):m.group(2) for m in matches}
    expected_prefixes={
        'feature-contracts': (
            '    name: Feature contracts (${{ matrix.mode }})\n'
            '    runs-on: ubuntu-24.04\n'
            '    # Full ordinary desktop contracts exceeded the prior outer job budget.\n'
            '    # Per-case bounds and all acceptance gates stay unchanged.\n'
            '    timeout-minutes: 60\n'
            '    strategy:\n'
            '      fail-fast: false\n'
            '      matrix:\n'
            '        include:\n'
            '        - mode: default\n'
            "          flags: ''\n"
            '        - mode: core-only\n'
            '          flags: --no-default-features\n'
            '        - mode: desktop\n'
            '          flags: --features desktop\n'
            '        - mode: accepted-pressure-warm-start\n'
            '          flags: --features accepted-pressure-warm-start\n'
        ),
        'executable-contracts': (
            '    runs-on: ubuntu-24.04\n'
            '    timeout-minutes: 30\n'
        ),
        'core-and-executable': (
            '    name: core-and-executable\n'
            '    needs:\n'
            '    - feature-contracts\n'
            '    - executable-contracts\n'
            '    if: always()\n'
            '    runs-on: ubuntu-24.04\n'
            '    timeout-minutes: 30\n'
        ),
    }
    require(list(parsed)==list(expected_prefixes),'exact independent jobs and original required status')
    for name,prefix in expected_prefixes.items():
        require(parsed[name].split('    steps:\n',1)[0]==prefix,'runner/budget/matrix/dependencies: '+name)
    feature=[old[0],isolated_setup,
        '- name: Strict lints for selected features\n  run: |\n    cargo clippy --locked ${{ matrix.flags }} --all-targets -- -D warnings\n',
        '- name: Install pinned test runner\n'
        '  run: |\n'
        "    curl --fail --location --retry 3 --proto '=https' --tlsv1.2 \\\n"
        '      https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.154/cargo-nextest-0.9.154-x86_64-unknown-linux-gnu.tar.gz \\\n'
        '      -o "$RUNNER_TEMP/cargo-nextest.tar.gz"\n'
        '    # SHA256 of the official 0.9.154 Linux x86_64 release asset.\n'
        '    printf \'%s  %s\\n\' 4168dffaa1d41dd9490c7027e4f59fe654d0a139cebcc96bf418d42c7c4b0e31 "$RUNNER_TEMP/cargo-nextest.tar.gz" | sha256sum --check --strict\n'
        '    mkdir "$RUNNER_TEMP/cargo-nextest"\n'
        '    tar -xzf "$RUNNER_TEMP/cargo-nextest.tar.gz" -C "$RUNNER_TEMP/cargo-nextest"\n'
        '    echo "$RUNNER_TEMP/cargo-nextest" >> "$GITHUB_PATH"\n',
        '- name: Contract tests for selected features\n'
        '  run: |\n'
        '    # nextest runs tests from every binary side by side, but not doctests.\n'
        '    cargo nextest run --locked --no-fail-fast ${{ matrix.flags }}\n'
        '    cargo test --locked ${{ matrix.flags }} --doc\n',
        "- name: Inspect core-only dependency tree\n  if: matrix.mode == 'core-only'\n  run: |\n    cargo tree --locked --no-default-features\n"]
    common=old[:2]+[bootstrap_contracts,isolated_setup,
        '- name: Formatting\n  run: |\n    cargo fmt --all --check\n']+old[5:]
    gate=['- name: Require every existing qualification path\n  env:\n    FEATURE_RESULT: ${{ needs.feature-contracts.result }}\n    EXECUTABLE_RESULT: ${{ needs.executable-contracts.result }}\n  run: |\n    test "$FEATURE_RESULT" = success\n    test "$EXECUTABLE_RESULT" = success\n']
    for name,expected in [('feature-contracts',feature),('executable-contracts',common),('core-and-executable',gate)]:
        require(steps(parsed[name].split('    steps:\n',1)[1])==expected,'exact retained steps: '+name)
    # Explicitly link matrix expansion to every original lint/test/tree command.
    lint=old[3].split('  run: |\n',1)[1].splitlines()
    tests=old[4].split('  run: |\n',1)[1].splitlines()
    require([line.strip() for line in lint]==['cargo fmt --all --check']+[
        'cargo clippy --locked'+flags+' --all-targets -- -D warnings'
        for flags in ('',' --no-default-features',' --features desktop')], 'original lint inventory')
    require([line.strip() for line in tests]==[
        'cargo test --locked'+flags for flags in ('',' --no-default-features',' --features desktop')]+[
        'cargo tree --locked --no-default-features'],'original test/dependency inventory')

class ColumnVerifierTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.fixture = fixture("column_interface")
    def test_actual_consecutive_reconstruction_and_convergence(self):
        result=verify(self.fixture)
        self.assertEqual(len(result['results']),13)
        self.assertEqual(sum(row.get('coupled_intervals',0) for row in result['results']),64)
    def test_every_coupled_final_artifact_matches_last_accepted_frame(self):
        cases=[method+'-'+kind for method in ('jacobi-pcg-v1','sgs-pcg-v1') for kind in ('pulse','activation','mixed-rest')]
        changes=('nan_velocity','finite_velocity','noninteger_face','nan_geometry','finite_geometry','pixel','corrupt_png','missing_faces','missing_geometry','missing_png')
        for name in cases:
            for change in changes:
                with self.subTest(case=name,change=change),tempfile.TemporaryDirectory() as temporary:
                    demo=Path(temporary)/'demo';shutil.copytree(self.fixture,demo)
                    case=demo/name
                    if change.startswith('missing_'):
                        filename={'missing_faces':'final-faces.csv','missing_geometry':'final-geometry.csv','missing_png':'final.png'}[change]
                        (case/filename).unlink()
                    elif change=='corrupt_png':
                        (case/'final.png').write_bytes(b'not a PNG')
                    elif change=='pixel':
                        path=case/'final.png'
                        with Image.open(path) as original:image=original.copy()
                        image.putpixel((0,0),image.getpixel((0,0))^1);image.save(path)
                    else:
                        filename='final-geometry.csv' if change.endswith('geometry') else 'final-faces.csv'
                        field='top_fraction' if change.endswith('geometry') else 'axis' if change=='noninteger_face' else 'velocity'
                        path=case/filename
                        with path.open() as stream:
                            reader=csv.DictReader(stream);fields,rows=reader.fieldnames,list(reader)
                        rows[0][field]='nan' if change.startswith('nan_') else str(float(rows[0][field])+0.01)
                        with path.open('w',newline='') as stream:
                            writer=csv.DictWriter(stream,fieldnames=fields);writer.writeheader();writer.writerows(rows)
                    with self.assertRaises((ValueError,OSError)):verify(demo)
    def test_rust_ci_triggers_for_each_example_and_column_verifier(self):
        self.path_ledger=ci_path_ledger()
        for row in self.path_ledger['controls']:
            with self.subTest(event=row['event'],path=row['path']):
                self.assertTrue(row['matched_patterns'])
    def test_adversarial_finite_fields_ledgers_geometry_and_pixels(self):
        changes=('nan_pressure','inf_velocity','nan_fraction','nan_geometry','before','inward','outward','balance','budget','carry','nan_ledger','reconstruction_change','end_geometry','held_geometry','pressure_version','air_pressure','pixel','missing_frame','advection_fraction','advection_shape_mass_preserved')
        for change in changes:
            with self.subTest(change=change),tempfile.TemporaryDirectory() as temporary:
                demo=Path(temporary)/'demo';shutil.copytree(self.fixture,demo)
                case=demo/'jacobi-pcg-v1-activation'
                if change=='pixel':
                    path=case/'frame-01.png'
                    with Image.open(path) as original: image=original.copy()
                    image.putpixel((0,0),image.getpixel((0,0))^1);image.save(path)
                elif change=='missing_frame': (case/'frame-01-cells.csv').unlink()
                elif change=='advection_shape_mass_preserved':
                    path=demo/'advection-n16-c025/final-cells.csv'
                    with path.open() as stream:
                        reader=csv.DictReader(stream);fields,rows=reader.fieldnames,list(reader)
                    rows[24]['fraction']=str(float(rows[24]['fraction'])+.01)
                    rows[25]['fraction']=str(float(rows[25]['fraction'])-.01)
                    with path.open('w',newline='') as stream:
                        writer=csv.DictWriter(stream,fieldnames=fields);writer.writeheader();writer.writerows(rows)

                else:
                    filename,field,index,value={
                        'nan_pressure':('frame-01-cells.csv','pressure',0,'nan'),
                        'inf_velocity':('frame-01-faces.csv','velocity',0,'inf'),
                        'nan_fraction':('initial-cells.csv','fraction',0,'nan'),
                        'nan_geometry':('frame-01-geometry.csv','top_fraction',0,'nan'),
                        'before':('steps.csv','volume_before',0,'999'),
                        'inward':('steps.csv','inward',0,'999'),
                        'outward':('steps.csv','outward',0,'999'),
                        'balance':('steps.csv','balance',0,'999'),
                        'budget':('steps.csv','budget',0,'999'),
                        'carry':('steps.csv','volume_before',1,'999'),
                        'nan_ledger':('steps.csv','balance',0,'nan'),
                        'reconstruction_change':('steps.csv','reconstruction_change',0,'999'),
                        'end_geometry':('frame-01-geometry.csv','top_fraction',0,'.25'),
                        'held_geometry':('frame-01-geometry.csv','pressure_top_fraction',0,'.25'),
                        'pressure_version':('frame-01-geometry.csv','pressure_geometry_version',0,'999'),
                        'air_pressure':('frame-01-cells.csv','pressure',2,'.25'),
                        'advection_fraction':('final-cells.csv','fraction',33,'.75'),
                    }[change]
                    if change=='advection_fraction': case=demo/'advection-n16-c025'
                    path=case/filename
                    with path.open() as stream:
                        reader=csv.DictReader(stream);fields,rows=reader.fieldnames,list(reader)
                    rows[index][field]=value
                    with path.open('w',newline='') as stream:
                        writer=csv.DictWriter(stream,fieldnames=fields);writer.writeheader();writer.writerows(rows)
                with self.assertRaises((ValueError,FileNotFoundError)): verify(demo)
class CiBudgetContract(unittest.TestCase):
    # These source-only checks must not construct the numerical verifier fixture.
    def test_ci_budget_preserves_every_existing_job_check(self):
        frozen=(ROOT/'evidence/column-interface-final-artifacts/trials/frozen-workflow.yml').read_text()
        current=(ROOT/'.github/workflows/rust-rheon.yml').read_text()
        verify_split_ci_budget(frozen,current)
    def test_warm_feature_mode_requires_exact_additive_coverage(self):
        frozen=(ROOT/'evidence/column-interface-final-artifacts/trials/frozen-workflow.yml').read_text()
        current=(ROOT/'.github/workflows/rust-rheon.yml').read_text()
        row=('        - mode: accepted-pressure-warm-start\n'
             '          flags: --features accepted-pressure-warm-start\n')
        self.assertEqual(current.count(row),1)
        mutations={
            'missing warm mode':(row,''),
            'wrong warm mode':('        - mode: accepted-pressure-warm-start\n','        - mode: optional-pressure\n'),
            'wrong warm feature':('          flags: --features accepted-pressure-warm-start\n','          flags: --features parallel\n'),
            'duplicate warm mode':(row,row+row),
        }
        for name,(before,after) in mutations.items():
            with self.subTest(change=name),self.assertRaisesRegex(ValueError,'runner/budget/matrix/dependencies: feature-contracts'):
                verify_split_ci_budget(frozen,current.replace(before,after,1))
    def test_split_ci_budget_rejects_removed_checks_and_early_success(self):
        frozen=(ROOT/'evidence/column-interface-final-artifacts/trials/frozen-workflow.yml').read_text()
        current=(ROOT/'.github/workflows/rust-rheon.yml').read_text()
        mutations={
            'desktop':("        - mode: desktop\n          flags: --features desktop\n",''),
            'lint':(' --all-targets -- -D warnings',''),
            'test':('cargo nextest run --locked --no-fail-fast ${{ matrix.flags }}','cargo nextest run --locked --no-fail-fast'),
            'doctest':('cargo test --locked ${{ matrix.flags }} --doc',''),
            'test runner digest':('4168dffaa1d4','000000000000'),
            'dependency tree':('cargo tree --locked --no-default-features','cargo tree --locked'),
            'smoke gate':("assert result['last_divergence_max'] <= 1e-5","assert True"),
            'early success':('    - executable-contracts\n',''),
            'skip success':('test "$EXECUTABLE_RESULT" = success','true'),
            'credential persistence':('persist-credentials: false','persist-credentials: true'),
            'Python dependency':('Pillow==12.3.0','Pillow'),
            'SciPy pin':('scipy==1.17.0','scipy'),
            'SciPy removal':(' scipy==1.17.0',''),
            'BLAS threads':("OPENBLAS_NUM_THREADS: '1'","OPENBLAS_NUM_THREADS: '4'"),
            'time limit':('timeout-minutes: 30','timeout-minutes: 60'),
        }
        for name,(before,after) in mutations.items():
            with self.subTest(change=name):
                self.assertIn(before,current)
                with self.assertRaises(ValueError):
                    verify_split_ci_budget(frozen,current.replace(before,after))
    def test_feature_job_requires_exact_reviewed_outer_budget(self):
        frozen=(ROOT/'evidence/column-interface-final-artifacts/trials/frozen-workflow.yml').read_text()
        current=(ROOT/'.github/workflows/rust-rheon.yml').read_text()
        verify_split_ci_budget(frozen,current)
        feature=current.split('  feature-contracts:\n',1)[1].split('  executable-contracts:\n',1)[0]
        self.assertEqual(feature.count('    timeout-minutes: 60\n'),1)
        for budget in (30,59,61):
            with self.subTest(budget=budget),self.assertRaisesRegex(ValueError,'runner/budget/matrix/dependencies: feature-contracts'):
                verify_split_ci_budget(frozen,current.replace('    timeout-minutes: 60\n',f'    timeout-minutes: {budget}\n',1))
        with self.assertRaisesRegex(ValueError,'runner/budget/matrix/dependencies: feature-contracts'):
            verify_split_ci_budget(frozen,current.replace('    timeout-minutes: 60\n','',1))
    def test_only_exact_reviewed_isolated_setup_and_additive_contracts_are_allowed(self):
        frozen=(ROOT/'evidence/column-interface-final-artifacts/trials/frozen-workflow.yml').read_text()
        current=(ROOT/'.github/workflows/rust-rheon.yml').read_text()
        verify_split_ci_budget(frozen,current)
        setup=('    - name: Select official pinned Rust toolchain\n'
            '      run: python3 tools/setup_ci_rust.py\n')
        contracts=('    - name: Check isolated Rust bootstrap contracts\n'
            '      run: |\n'
            '        python3 -m unittest discover -s tools -p test_setup_ci_rust.py\n'
            '        python3 -O -m unittest discover -s tools -p test_setup_ci_rust.py\n')
        self.assertEqual(current.count(setup),2)
        self.assertEqual(current.count(contracts),1)
        legacy=('    - name: Select official pinned Rust toolchain\n'
            '      run: |\n'
            '        rustup toolchain install 1.92.0 --profile minimal --component rustfmt --component clippy\n'
            '        rustc --version --verbose\n'
            '        cargo --version\n')
        mutations={
            'ambient setup restored':(setup,legacy),
            'different helper':('run: python3 tools/setup_ci_rust.py','run: python3 tools/unreviewed_setup.py'),
            'swallowed setup failure':('run: python3 tools/setup_ci_rust.py','run: python3 tools/setup_ci_rust.py || true'),
            'conditional setup skip':(setup,setup.replace('      run:', '      if: false\n      run:')),
            'removed setup':(setup,''),
            'removed bootstrap contracts':(contracts,''),
            'removed optimized check':('        python3 -O -m unittest discover -s tools -p test_setup_ci_rust.py\n',''),
            'contracts after setup':(contracts+setup,setup+contracts),
            'duplicate bootstrap contracts':(contracts,contracts+contracts),
            'unreviewed additive step':(contracts,contracts+'    - name: Unreviewed bypass\n      run: true\n'),
        }
        for name,(before,after) in mutations.items():
            with self.subTest(change=name):
                self.assertIn(before,current)
                with self.assertRaises(ValueError):
                    verify_split_ci_budget(frozen,current.replace(before,after,1))
        with self.assertRaisesRegex(ValueError,'immutable former Rust setup'):
            verify_split_ci_budget(frozen.replace('rustup toolchain install 1.92.0','rustup toolchain install stable'),current)

if __name__=='__main__': unittest.main()
