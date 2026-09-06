# The door, and then the sky.
Observatory::Application.routes.draw do
  devise_for :user

  draw(:sky)
end
