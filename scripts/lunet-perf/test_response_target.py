import ctypes
import unittest

from response_target import A, IDLE, PRESSED, Response, XState


class ResponseTests(unittest.TestCase):
    def test_xinput_abi(self):
        state = XState.from_buffer_copy(bytes.fromhex("01000000 0010 0102 0100020003000400"))
        self.assertEqual(ctypes.sizeof(XState), 16)
        self.assertEqual(state.packet, 1)
        self.assertEqual(state.buttons, A)
        self.assertEqual(list(state.triggers), [1, 2])
        self.assertEqual(list(state.sticks), [1, 2, 3, 4])

    def test_only_centre_changes_on_a(self):
        self.assertEqual(IDLE, ("#00e8e8", "#ffffff", "#000000", "#000000", "#ef00ef"))
        self.assertEqual(PRESSED, (*IDLE[:2], "#ffffff", *IDLE[3:]))
        response = Response()
        self.assertEqual(response.update(0x2000), IDLE)
        self.assertEqual(response.update(A | 0x2000), PRESSED)
        self.assertEqual(response.update(A), PRESSED)
        self.assertEqual(response.presses, 1)
        self.assertEqual(response.update(0), IDLE)
        self.assertEqual(response.update(A), PRESSED)
        self.assertEqual(response.presses, 2)

    def test_requires_neutral_after_connection_or_focus_loss(self):
        response = Response()
        self.assertIsNone(response.update(A))
        self.assertEqual(response.update(0), IDLE)
        self.assertIsNone(response.update(None))
        self.assertIsNone(response.update(A))
        self.assertEqual(response.presses, 0)
        self.assertEqual(response.update(0), IDLE)
        self.assertEqual(response.update(A), PRESSED)
        self.assertIsNone(response.update(None))
        self.assertIsNone(response.update(A))
        self.assertEqual(response.presses, 1)


if __name__ == "__main__":
    unittest.main()
