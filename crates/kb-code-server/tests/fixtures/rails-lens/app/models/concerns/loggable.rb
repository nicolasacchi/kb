# Writes the hour next to what happened to a thing.
module Loggable
  def note_hour = update!(hour: Time.now.hour)
end
