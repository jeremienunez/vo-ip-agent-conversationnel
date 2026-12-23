Feature: Transferring a call
  Someone gives their place in a conversation to another person.

  Background:
    Given Alice and Bob have a registered phone
    And Carol has a registered phone
    And Alice and Bob are in conversation

  Scenario: Transferring without asking first
    When Bob transfers the call to Carol
    And Carol answers
    Then Bob is told that the transfer succeeded
    And the call is over for Bob
    And Alice and Carol hear each other

  Scenario: The new person does not take the call
    When Bob transfers the call to Carol
    And Carol declines, being busy
    Then Bob is told that the transfer failed
    And Alice and Bob hear each other

  Scenario: Asking the new person first
    When Bob puts Alice on hold
    And Bob and Carol are in conversation
    Then Bob and Carol hear each other
    When Bob connects Alice with Carol
    Then Bob is told that the transfer succeeded
    And both calls are over for Bob
    And Alice and Carol hear each other
