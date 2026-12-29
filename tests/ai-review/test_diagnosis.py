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
    def receipt(self, reply, status=200):
        body = encoded(reply)
        output = io.StringIO()
        with (patch.object(socket, "create_connection", side_effect=AssertionError),
              patch.object(ssl.SSLContext, "load_default_certs"),
              patch.object(http.client, "HTTPSConnection") as https,
              redirect_stdout(output)):
            connection = https.return_value
            response = connection.getresponse.return_value
            response.status = status
            response.getheader.side_effect = {
                "Content-Type": "application/json", "Content-Length": str(len(body)),
            }.get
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
        self.assertEqual(self.receipt({"unexpected": CANARY}), {"code": "INVALID_RESPONSE"})
        self.rejected(invalid_schema)
