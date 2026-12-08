import unittest

from phoneme_farm.text import normalise, prepare, split_sentences


class NormaliseTest(unittest.TestCase):
    def test_initials_keep_their_name(self):
        self.assertEqual(
            normalise("Robert J. Green met the U.S. delegation."),
            "Robert J Green met the U S delegation.",
        )

    def test_abbreviations_expand(self):
        self.assertEqual(normalise("Dr. Smith and Mrs. Doe."), "Doctor Smith and Missus Doe.")

    def test_months_expand(self):
        self.assertEqual(normalise("Signed on Jan. 5."), "Signed on January five.")

    def test_numbers_become_words(self):
        self.assertEqual(normalise("It rose 3.5 percent."), "It rose three point five percent.")

    def test_links_are_spoken_as_link(self):
        self.assertEqual(normalise("See https://example.com/a for details."), "See link for details.")


class SplitTest(unittest.TestCase):
    def test_does_not_split_initials(self):
        self.assertEqual(
            split_sentences("Robert J. Green met the U.S. delegation at 8 p.m. on Jan. 5."),
            ["Robert J. Green met the U.S. delegation at 8 p.m. on Jan. 5."],
        )

    def test_splits_real_sentences(self):
        pieces = split_sentences(
            "The first sentence is long enough to stand on its own here. "
            "The second sentence also carries enough words to keep."
        )
        self.assertEqual(len(pieces), 2)

    def test_prepare_normalises_then_splits(self):
        pieces = prepare(
            "Dr. Smith arrived at 8 p.m. He discussed the E.U. report with Robert J. Green. "
            "Then he left."
        )
        self.assertGreaterEqual(len(pieces), 2)
        self.assertTrue(all("E.U" not in p for p in pieces))


if __name__ == "__main__":
    unittest.main()
