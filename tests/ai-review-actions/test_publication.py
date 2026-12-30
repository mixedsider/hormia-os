from support import BASE, BOT, CANARY, FILENAME, HEAD, LABEL, MARKER, USER, Pipeline


class Publication(Pipeline):
    def test_only_trusted_fixed_output_can_be_published(self):
        for mutation in ({"reviewed_sha": BASE}, {"comment": CANARY}, {"status": "PARTIAL"},
                         {"code": "ERROR"}, {"coverage": {"complete": False}},
                         {"summary": "변조된 요약"},
                         {"findings": [{"category": "private_review", "path": CANARY}]}):
            with self.subTest(mutation=mutation):
                case = Pipeline()
                case.setUp()
                try:
                    case.reply = lambda result: {**result, **mutation}
                    self.assertNotEqual(case.through(), 0)
                    self.assertEqual(len(case.models), 1)
                    self.assertEqual(case.gh.comments, [])
                finally:
                    case.doCleanups()

    def test_summary_and_message_are_published(self):
        self.summary = "변경된 함수를 검토했습니다. 예외 처리 누락 1건이 확인되었습니다."
        self.findings = [{"severity": "P1", "category": "crash", "remediation": "handle_error",
                          "path": FILENAME, "line": 1,
                          "message": "호출 실패 시 예외가 처리되지 않습니다. 오류 분기를 추가하세요."}]
        self.assertEqual(self.through(), 0)
        body = self.gh.comments[0]["body"]
        self.assertIn("검토 범위: 1/1개 파일", body)
        self.assertIn("### 리뷰 요약\n" + self.summary, body)
        self.assertIn("호출 실패 시 예외가 처리되지 않습니다", body)

    def test_private_finding_stays_private(self):
        self.summary = "비공개 요약 누출 테스트"
        self.findings = [{"severity": "P0", "category": "security", "remediation": "private_review",
                          "path": FILENAME, "line": 1, "message": "비공개 상세 누출 테스트"}]
        self.assertEqual(self.through(), 0)
        body = self.gh.comments[0]["body"]
        self.assertNotIn(FILENAME, body)
        self.assertNotIn("PASS", body)
        self.assertNotIn("비공개 요약 누출 테스트", body)
        self.assertNotIn("비공개 상세 누출 테스트", body)
        self.assertIn("비공개", body)

    def test_spoofed_marker_untouched_and_bot_result_not_duplicated(self):
        body = MARKER + "\nAgent: hormia-ai-review\nReviewed-SHA: " + HEAD
        self.gh.comment(USER, body)
        self.assertEqual(self.through(), 0)
        self.assertEqual(len(self.gh.comments), 2)
        self.assertEqual(self.gh.comments[0]["body"], body)
        self.assertEqual(self.gh.comments[1]["user"], BOT)
        self.assertNotEqual(self.stage("publish"), 0)
        self.assertEqual(len(self.gh.comments), 2)
        self.assertEqual(self.gh.pr["labels"], [LABEL])

    def test_untrusted_label_actor_fails_readback(self):
        self.gh.actor = USER
        self.assertNotEqual(self.through(), 0)
        self.assertEqual(self.gh.pr["labels"], [LABEL])
        self.assertEqual(len(self.gh.comments), 1)

    def test_engine_errors_never_post(self):
        self.findings = [{"category": CANARY}]
        self.assertNotEqual(self.through(), 0)
        self.assertEqual(len(self.models), 1)
        self.assertEqual(self.gh.comments, [])

    def test_engine_cannot_repeat_with_same_receipt(self):
        self.assertEqual(self.through("engine"), 0)
        self.assertNotEqual(self.stage("engine"), 0)
        self.assertEqual(len(self.models), 1)

    def test_invalid_configuration_fails_closed(self):
        for field, value in (("AI_REVIEW_ENABLED", "TRUE"), ("AI_REVIEW_MAX_FINDINGS", "6"),
                             ("AI_REVIEW_MODEL", "router/auto"), ("AI_REVIEW_EFFORT", "high\n")):
            old = self.env[field]
            with self.subTest(field=field):
                self.env[field] = value
                self.expect_stop()
                self.env[field] = old
