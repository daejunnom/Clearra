function Invoke-ProductE2ET4GoldenCases {
    # The old diagnostic fixtures remain negative probes. Keep their queues,
    # board and rule profiles on the public search route for positive checks.
    $fixed4L = @("--format", "json", "pc", "--lines", "4", "--queue", "IIOOOIIOOO",
        "--no-hold", "--max-patterns", "1")
    Invoke-ProductE2ECommandCase `
        -Name "T4 pc 4L fixed candidate budget golden contract (complete search and limits)" `
        -FixturePath "tests/fixtures/product/pc_4l_fixed_candidate_budget.json" `
        -CommandArgs $fixed4L -CheckOutput {
            param($json)
            Assert-ProductE2EPcResult $json "pc" 159 10
            Assert-ProductE2EJsonFieldUniqueEquals $json "normalized_solution_set_hash" "cts1:b8b5da81fd584666"
            Assert-ProductE2EJsonFieldUniqueEquals $json "packing_candidate_is_solution" $false
        } -CheckRelatedCommands {
            Assert-ProductE2ERetiredCommand (Get-FixtureCommandArgs "tests/fixtures/product/pc_4l_fixed_candidate_budget.json")
            Assert-ProductE2ERetiredCommand ($fixed4L + @("--max-candidates", "1"))
            # A supported pattern budget must fail closed, never silently drop
            # the unsuccessful alternative and report full coverage.
            $limit = Invoke-ProductE2EClearra @("--format", "json", "pc", "--lines", "2",
                "--patterns", "IIOO[OT]", "--no-hold", "--max-patterns", "1")
            if ($limit.ExitCode -ne 2 -or
                $limit.Output.Trim() -cnotmatch '^error E_CLI_INVALID_VALUE [^{}\r\n]*queue pattern expands beyond the limit of 1$') {
                throw "expected a pattern-budget rejection from $($limit.Command): $($limit.Output)"
            }
        }

    # With six cells occupied and one I, the exact cleared frame is one row.
    Invoke-ProductE2ECommandCase `
        -Name "T4 scenario clear-to-empty golden contract" `
        -FixturePath "tests/fixtures/product/scenario_clear_to_empty.json" `
        -CommandArgs @("--format", "json", "pc", "--lines", "1", "--board-mask", "0x3f0",
            "--height", "1", "--pieces", "1", "--queue", "I", "--hold", "empty", "--rule", "srs") `
        -CheckOutput {
            param($json)
            Assert-ProductE2EPcResult $json "pc-scenario" 1 1
            Assert-ProductE2EJsonFieldUniqueEquals $json "normalized_solution_set_hash" "cts1:1d1a625586ab2220"
            Assert-ProductE2EJsonFieldUniqueEquals $json "sample_trace_available" $true
            Assert-ProductE2EJsonFieldUniqueEquals $json "trace_retention_truncated" $false
            Assert-ProductE2EScenarioPath $CommandArgs 1 "0x00000000000003f0" "0x000000000000000f"
            Assert-ProductE2ERetiredCommand (Get-FixtureCommandArgs "tests/fixtures/product/scenario_clear_to_empty.json")
        }

    # The top row accepts a horizontal I, an O and a T. All six orders are
    # covered, but replacing T with S leaves an unsolvable alternative.
    $bag = @("--format", "json", "pc", "--lines", "2", "--height", "2",
        "--board-mask", "0x8034f", "--pieces", "3", "--no-hold")
    Invoke-ProductE2ECommandCase `
        -Name "T4 percent uniform bag golden contract (PC coverage)" `
        -FixturePath "tests/fixtures/product/percent_uniform_bag.json" `
        -CommandArgs ($bag + @("--queue", "IOT")) -CheckOutput {
            param($json)
            Assert-ProductE2EPcResult $json "pc-scenario" 1 3
            $orders = Read-ProductE2EProbeJson ($bag + @("--patterns", "[IOT]!"))
            Assert-ProductE2EPcResult $orders "pc-scenario" 1 3 -Patterns 6 -Covered 6
            $partial = Read-ProductE2EProbeJson ($bag + @("--patterns", "IO[TS]"))
            Assert-ProductE2EPcResult $partial "pc-scenario" 1 3 -Patterns 2 -Covered 1
            Assert-ProductE2ERetiredCommand (Get-FixtureCommandArgs "tests/fixtures/product/percent_uniform_bag.json")
        }

    $rules = @("--format", "json", "pc", "--lines", "2", "--queue", "IIOOO", "--no-hold", "--rule")
    Invoke-ProductE2ECommandCase `
        -Name "T4 rules verify basic golden contract (product kick profiles)" `
        -FixturePath "tests/fixtures/product/rules_verify_basic.json" `
        -CommandArgs ($rules + "srs") -CheckOutput {
            param($json)
            Assert-ProductE2EKickProfile $json "srs" "srs-90" 56
            Assert-ProductE2EPcResult $json "pc" 4 5
            foreach ($profile in @(
                @("srs-plus", "srs-plus-180", 80),
                @("srs-x", "srs-x", 84),
                @("jstris-180", "jstris-180", 72)
            )) {
                $result = Read-ProductE2EProbeJson ($rules + $profile[0])
                Assert-ProductE2EKickProfile $result $profile[0] $profile[1] $profile[2]
                Assert-ProductE2EPcResult $result "pc" 4 5
                Assert-ProductE2EJsonFieldSame $json $result "normalized_solution_set_hash"
            }
            Assert-ProductE2ERetiredCommand (Get-FixtureCommandArgs "tests/fixtures/product/rules_verify_basic.json")
        }
}
