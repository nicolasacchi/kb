# Everything above the roof.
namespace :sky do
  resources :plates, only: %i[index show] do
    resources :exposures, only: [:create]
    member do
      post :stack_exposures
    end
    collection do
      get :find_blurred
    end
  end
end
