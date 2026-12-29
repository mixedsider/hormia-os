"""Synthetic wire cases for the publisher-only failure receipt."""

import http.client
import io
import json
import socket
import ssl
from contextlib import redirect_stdout
from unittest.mock import patch

from support import ARGS, CANARY, ENV, ReviewCase, assembly, completion, encoded, review


class DiagnosticReceipt(ReviewCase):
    def receipt(self, reply, status=200, headers=None):
        body = encoded(reply)
        output = io.StringIO()
        with (patch.object(socket, "create_connection", side_effect=AssertionError),
              patch.object(ssl.SSLContext, "load_default_certs"),
              patch.object(http.client, "HTTPSConnection") as https,
              redirect_stdout(output)):
            connection = https.return_value
            response = connection.getresponse.return_value
            response.status = status
            response.getheader.side_effect = (headers if headers is not None else {
                "Content-Type": "application/json", "Content-Length": str(len(body)),
            }).get
            response.read.return_value = body
            result = review.main(["--diagnostic", *ARGS], ENV, io.BytesIO(encoded(assembly())))
            connection.request.assert_called_once()
            if status != 200:
                response.read.assert_not_called()
        self.assertNotIn(CANARY, output.getvalue())
        self.assertNotIn(ENV["OPENROUTER_API_KEY"], output.getvalue())
        self.assertEqual(result, 4)
        return json.loads(output.getvalue())

    def test_diagnostic_receipt_keeps_only_allowlisted_http_status(self):
        for status, expected in ((429, {"code": "HTTP_ERROR", "http_status": 429}),
                                 (302, {"code": "HTTP_ERROR"}),
                                 (499, {"code": "HTTP_ERROR"})):
            with self.subTest(status=status):
                self.assertEqual(self.receipt({"error": CANARY}, status), expected)

    def test_documented_http_200_error_shapes_never_become_success(self):
        error = {"code": 502, "message": CANARY, "metadata": {"detail": ENV["OPENROUTER_API_KEY"]}}
        top, choice = {**completion([]), "error": error}, completion([])
        choice["choices"][0]["error"] = error
        for reply in (top, choice, {"error": error}):
            with self.subTest():
                self.assertEqual(self.receipt(reply), {"code": "PROVIDER_ERROR"})
                self.rejected(reply)

    def test_invalid_model_schema_is_not_an_invalid_transport_envelope(self):
        invalid_schema = completion([])
        invalid_schema["choices"][0]["message"]["content"] = encoded({"unexpected": CANARY}).decode()
        self.assertEqual(self.receipt(invalid_schema), {"code": "INVALID_SCHEMA"})
        self.assertEqual(self.receipt({"unexpected": CANARY}),
                         {"code": "INVALID_RESPONSE", "reason": "ENVELOPE_SHAPE"})
        self.rejected(invalid_schema)

    def test_receipt_distinguishes_response_boundaries(self):
        good = completion([])
        one = good["choices"][0]
        msg = one["message"]

        def choice(**changes):
            return {"choices": [{**one, **changes}]}

        length = {"Content-Length": str(len(encoded(good)))}
        media = {"Content-Type": "application/json"}
        for reason, reply, headers in (
            ("HTTP_MEDIA_TYPE", good, {**length, "Content-Type": CANARY}),
            ("HTTP_ENCODING", good, {**length, **media, "Content-Encoding": CANARY}),
            ("HTTP_FRAMING", good, {**media, "Transfer-Encoding": CANARY}),
            ("HTTP_FRAMING", good, {**length, **media, "Transfer-Encoding": "chunked"}),
            ("HTTP_BODY_LENGTH", good, {**media, "Content-Length": str(len(encoded(good)) + 1)}),
            ("ENVELOPE_JSON", b'{"field":"' + CANARY.encode(), None),
            ("ENVELOPE_SHAPE", {**good, CANARY: CANARY}, None),
            ("ENVELOPE_SHAPE", {**good, "error": {"message": CANARY}}, None),
            ("CHOICES_SHAPE", {"choices": [one, one]}, None),
            ("CHOICE_SHAPE", {"choices": [None]}, None),
            ("CHOICE_SHAPE", choice(index=True), None),
            ("CHOICE_SHAPE", choice(error=CANARY), None),
            ("FINISH_LENGTH", choice(finish_reason="length", native_finish_reason="completed"), None),
            ("FINISH_FILTERED", choice(finish_reason="content_filter"), None),
            ("FINISH_TOOL", choice(finish_reason="tool_calls"), None),
            ("FINISH_ERROR", choice(finish_reason="error"), None),
            ("FINISH_UNKNOWN", choice(finish_reason=CANARY), None),
            ("FINISH_UNKNOWN", choice(finish_reason={}), None),
            ("NATIVE_FINISH_UNKNOWN", choice(native_finish_reason=CANARY), None),
            ("MESSAGE_SHAPE", choice(message={**msg, CANARY: CANARY}), None),
            ("MESSAGE_SHAPE", choice(message={**msg, "role": CANARY}), None),
            ("MESSAGE_SHAPE", choice(message={**msg, "annotations": [CANARY]}), None),
            ("MESSAGE_REFUSAL", choice(message={**msg, "refusal": CANARY}), None),
            ("MESSAGE_TOOL", choice(message={**msg, "tool_calls": [CANARY]}), None),
            ("MESSAGE_TOOL", choice(message={**msg, "function_call": {}}), None),
            ("MESSAGE_CONTENT", choice(message={**msg, "content": [CANARY]}), None),
        ):
            with self.subTest(reason=reason):
                self.assertEqual(self.receipt(reply, headers=headers),
                                 {"code": "INVALID_RESPONSE", "reason": reason})
