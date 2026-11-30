use std::collections::BTreeMap;
use std::time::Duration;

use kova_kernel::dag::graph::topological_layers;
use kova_kernel::platform::process::{inspect_process_identity, is_process_alive, ProcessLease};
use kova_kernel::{KernelConfig, KovaKernel};
use kova_protocol::dag::{
    CheckSpec, DependencyCondition, DependencyEdge, HealthProbe, JobArtifactSpec, JobSpec,
    JobStepSpec, ServiceSpec, ServiceState, StepRunStatus,
};
use kova_protocol::scope::ExecutionScope;

#[test]
fn dag_cycle_detection_reports_shortest_cycle_path() {
    // Graph contains both a 4-node cycle (a->b->c->d->a) and a shorter 2-node cycle (b->c->b).
    let nodes: Vec<String> = ["a", "b", "c", "d", "e"]
        .into_iter()
        .map(String::from)
        .collect();
    let edges = vec![
        ("a".into(), "b".into()),
        ("b".into(), "c".into()),
        ("c".into(), "d".into()),
        ("d".into(), "a".into()),
        ("c".into(), "b".into()),
        ("e".into(), "a".into()),
    ];

    let cycle = topological_layers(&nodes, &edges).expect_err("graph must detect cycle");
    assert_eq!(cycle.first(), cycle.last());
    assert_eq!(
        cycle.len(),
        3,
        "expected shortest 2-edge cycle [b, c, b], got {cycle:?}"
    );
    assert!(cycle.contains(&"b".to_string()) && cycle.contains(&"c".to_string()));
}

#[tokio::test]
async fn service_topological_up_and_reverse_down_kills_grandchildren_zero_residue() {
    let tmp = tempfile::tempdir().unwrap();
    let kernel = KovaKernel::boot(KernelConfig::for_home(tmp.path().join("kova-home")))
        .await
        .unwrap();

    let order_log = tmp.path().join("order.log");
    let grandchild_pid_file = tmp.path().join("grandchild.pid");

    // Service A: starts first, logs startup, stays alive until terminated.
    let script_a = format!(
        "echo START_A >> '{}'; echo READY_A; trap 'echo STOP_A >> \"{}\"; exit 0' TERM; while true; do sleep 0.1; done",
        order_log.display(),
        order_log.display()
    );
    // Service B depends on A (Ready), spawns a sleeping grandchild and records its PID.
    let script_b = format!(
        "echo START_B >> '{}'; sleep 120 & echo $! > '{}'; trap 'echo STOP_B >> \"{}\"; exit 0' TERM; while true; do sleep 0.1; done",
        order_log.display(),
        grandchild_pid_file.display(),
        order_log.display()
    );

    kernel
        .dag
        .services
        .register(ServiceSpec {
            id: "svc-a".into(),
            name: "Service A".into(),
            scope: ExecutionScope::global(),
            exe: "/bin/sh".into(),
            args: vec!["-c".into(), script_a],
            cwd: None,
            env: BTreeMap::new(),
            secret_refs: Vec::new(),
            ports: Vec::new(),
            dependencies: Vec::new(),
            health_probe: Some(HealthProbe::LogRegex {
                pattern: "READY_A".into(),
            }),
            auto_restart: false,
            stop_timeout_ms: 1500,
        })
        .unwrap();

    kernel
        .dag
        .services
        .register(ServiceSpec {
            id: "svc-b".into(),
            name: "Service B".into(),
            scope: ExecutionScope::global(),
            exe: "/bin/sh".into(),
            args: vec!["-c".into(), script_b],
            cwd: None,
            env: BTreeMap::new(),
            secret_refs: Vec::new(),
            ports: Vec::new(),
            dependencies: vec![DependencyEdge {
                from: "svc-a".into(),
                to: "svc-b".into(),
                condition: DependencyCondition::Ready,
            }],
            health_probe: None,
            auto_restart: false,
            stop_timeout_ms: 1500,
        })
        .unwrap();

    let started = kernel.dag.services.up(None).await.unwrap();
    assert_eq!(started.len(), 2);
    assert_eq!(started[0].spec_id, "svc-a");
    assert_eq!(started[1].spec_id, "svc-b");
    assert_eq!(started[0].state, ServiceState::Running);
    assert_eq!(started[1].state, ServiceState::Running);

    // Wait briefly until Service B writes its grandchild PID file.
    let mut gc_pid: Option<u32> = None;
    for _ in 0..30 {
        if let Ok(raw) = std::fs::read_to_string(&grandchild_pid_file) {
            if let Ok(pid) = raw.trim().parse::<u32>() {
                gc_pid = Some(pid);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let gc_pid = gc_pid.expect("grandchild pid should be recorded");
    assert!(
        is_process_alive(gc_pid),
        "grandchild must be alive before down()"
    );

    let stopped = kernel.dag.services.down(None).await.unwrap();
    assert_eq!(stopped.len(), 2);
    // Reverse topological shutdown: svc-b stops strictly before svc-a.
    assert_eq!(stopped[0].spec_id, "svc-b");
    assert_eq!(stopped[1].spec_id, "svc-a");

    // Verify grandchild process was also terminated by PGID killpg with zero residue.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !is_process_alive(gc_pid),
        "grandchild pid {gc_pid} leaked after service tree shutdown"
    );
    assert!(
        kernel.storage.list_process_leases().unwrap().is_empty(),
        "process_leases must be empty after clean shutdown"
    );

    let log_text = std::fs::read_to_string(&order_log).unwrap();
    let lines: Vec<&str> = log_text.lines().collect();
    let start_a = lines.iter().position(|&l| l == "START_A").unwrap();
    let start_b = lines.iter().position(|&l| l == "START_B").unwrap();
    assert!(start_a < start_b, "A must start before B: {lines:?}");

    kernel.shutdown().await;
}

#[tokio::test]
async fn orphan_reconciliation_reaps_verified_orphan_and_protects_mismatched_pid() {
    let tmp = tempfile::tempdir().unwrap();
    let kova_home = tmp.path().join("kova-home");

    // Spawn an orphan sleeper in its own process group.
    let mut child = {
        let mut cmd = std::process::Command::new("sleep");
        cmd.arg("60");
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        cmd.spawn().unwrap()
    };
    let orphan_pid = child.id();
    let (start_time, exe_path) =
        inspect_process_identity(orphan_pid).expect("inspect orphan identity");

    // Seed process_leases in state.db BEFORE booting kernel:
    // 1) Genuine orphan lease matching start_time + exe
    // 2) Current test process PID with WRONG start_time (simulating PID reuse -> MUST NOT kill!)
    {
        let db = kova_kernel::storage::KernelStorage::open(&kova_home.join("state.db")).unwrap();
        db.insert_process_lease(&ProcessLease {
            pid: orphan_pid,
            pgid_or_job: orphan_pid as i64,
            start_time_secs: start_time,
            exe_path,
            kind: "service".into(),
            owner_id: "crashed-svc".into(),
            created_at: start_time,
        })
        .unwrap();
        db.insert_process_lease(&ProcessLease {
            pid: std::process::id(),
            pgid_or_job: std::process::id() as i64,
            start_time_secs: 1, // Mismatched start_time -> PID reuse guard must skip!
            exe_path: "some-other-binary".into(),
            kind: "service".into(),
            owner_id: "reused-pid".into(),
            created_at: 1,
        })
        .unwrap();
    }

    let kernel = KovaKernel::boot(KernelConfig::for_home(kova_home))
        .await
        .unwrap();

    let _ = child.wait();
    assert!(
        !is_process_alive(orphan_pid),
        "verified orphan pid {orphan_pid} should have been reaped on boot"
    );
    assert!(kernel.storage.list_process_leases().unwrap().is_empty());

    kernel.shutdown().await;
}

#[tokio::test]
async fn job_pipeline_produces_artifact_lineage_and_supports_step_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let work_dir = tmp.path().join("work");
    std::fs::create_dir_all(&work_dir).unwrap();
    let kernel = KovaKernel::boot(KernelConfig::for_home(tmp.path().join("kova-home")))
        .await
        .unwrap();

    let step1_out = work_dir.join("stage1.txt");
    let step2_out = work_dir.join("final.json");
    let flag_file = work_dir.join("allow_step2.flag");

    let job = JobSpec {
        id: "etl-demo".into(),
        name: "Two-step ETL".into(),
        scope: ExecutionScope::global(),
        input_artifacts: vec!["seed-input".into()],
        steps: vec![
            JobStepSpec {
                id: "extract".into(),
                name: "Extract".into(),
                exe: "/bin/sh".into(),
                args: vec![
                    "-c".into(),
                    format!("printf 'raw-data' > '{}'", step1_out.display()),
                ],
                cwd: Some(work_dir.to_string_lossy().into_owned()),
                env: BTreeMap::new(),
                secret_refs: Vec::new(),
                depends_on: Vec::new(),
                output_artifacts: vec![JobArtifactSpec {
                    path: "stage1.txt".into(),
                    kind: "intermediate".into(),
                    mime: "text/plain".into(),
                }],
                timeout_ms: Some(10_000),
            },
            JobStepSpec {
                id: "transform".into(),
                name: "Transform".into(),
                exe: "/bin/sh".into(),
                args: vec![
                    "-c".into(),
                    format!(
                        "test -f '{}' && printf '{{\"ok\":true}}' > '{}'",
                        flag_file.display(),
                        step2_out.display()
                    ),
                ],
                cwd: Some(work_dir.to_string_lossy().into_owned()),
                env: BTreeMap::new(),
                secret_refs: Vec::new(),
                depends_on: vec!["extract".into()],
                output_artifacts: vec![JobArtifactSpec {
                    path: "final.json".into(),
                    kind: "dataset".into(),
                    mime: "application/json".into(),
                }],
                timeout_ms: Some(10_000),
            },
        ],
    };

    // First run: step 1 succeeds & registers artifact, step 2 fails because flag file is absent.
    let run1 = kernel.dag.jobs.run(job).await.unwrap();
    assert_eq!(run1.status, StepRunStatus::Failed);
    assert_eq!(run1.output_artifacts.len(), 1);
    let art1 = kernel
        .hub
        .artifacts
        .get(&run1.output_artifacts[0])
        .unwrap()
        .expect("stage1 artifact registered");
    assert_eq!(art1.producer_op_id, run1.run_id);

    // Fix condition and retry only step 2.
    std::fs::write(&flag_file, b"ok").unwrap();
    let retried = kernel
        .dag
        .jobs
        .retry_step(&run1.run_id, "transform")
        .await
        .unwrap();
    assert_eq!(retried.status, StepRunStatus::Succeeded);
    assert_eq!(retried.output_artifacts.len(), 2);

    kernel.shutdown().await;
}

#[tokio::test]
async fn check_runner_produces_test_report_and_emits_failure_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    let kernel = KovaKernel::boot(KernelConfig::for_home(tmp.path().join("kova-home")))
        .await
        .unwrap();

    let payload = r#"{"cases":[{"id":"t1","name":"math_ok","status":"passed","durationMs":4},{"id":"t2","name":"auth_fails","status":"failed","durationMs":12,"filePath":"src/auth.rs","line":42,"col":9,"message":"expected 200 got 401"}]}"#;
    kernel.dag.checks.register(CheckSpec {
        id: "unit-suite".into(),
        name: "Unit Suite".into(),
        scope: ExecutionScope::global(),
        exe: "/bin/sh".into(),
        args: vec!["-c".into(), format!("printf '%s' '{payload}'; exit 1")],
        cwd: None,
        env: BTreeMap::new(),
        failed_only_args: Vec::new(),
        timeout_ms: Some(10_000),
    });

    let report = kernel.dag.checks.run("unit-suite", false).await.unwrap();
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 1);
    assert_eq!(report.skipped, 0);

    let diags = kernel.telemetry.diagnostics.list(None, false);
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].file_path.as_deref(), Some("src/auth.rs"));
    assert_eq!(diags[0].line, Some(42));
    assert!(!diags[0].remediations.is_empty());

    kernel.shutdown().await;
}
