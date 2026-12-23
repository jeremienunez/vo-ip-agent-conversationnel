Feature: Putting someone on hold
  One of the two leaves the other waiting, then takes them back.

  Background:
    Given Alice and Bob have a registered phone
    And Alice and Bob are in conversation

  Scenario Outline: Either person can put the other on hold
    When <first> puts <other> on hold
    Then the call is on hold
    When <first> takes <other> back
    Then the call is no longer on hold
    And Alice and Bob hear each other

    Examples:
      | first | other |
      | Alice | Bob   |
      | Bob   | Alice |

  Scenario: Someone on hold can hang up
    When Alice puts Bob on hold
    And Bob hangs up
    Then the call is over for Alice
