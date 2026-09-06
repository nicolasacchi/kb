# Rings until somebody opens a window.
class NotifyJob < ApplicationJob
  def perform = 3.times { Bell.ring }
end
